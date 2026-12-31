#if !defined(PENGVIN_NATIVE)
#error "pengvin_vise.cpp must be compiled with PENGVIN_NATIVE to match core_objs ABI"
#endif

#include <pengvin_mod.h>
#include <vise.h>
#include <vise/cash.hpp>
#include <vise/entry_hook.hpp>
#include <vise/mod_package.hpp>
#include <vise/modshop_tables.hpp>
#include <vise/clothing_inventory.hpp>
#include <vise/code_locator.hpp>
#include <vise/compat/shvi_bridge.hpp>
#include <vise/core_config.hpp>
#include <vise/core_runtime.h>
#include <vise/door_natives.hpp>
#include <vise/entity_pools.hpp>
#include <vise/fault_guard.hpp>
#include <vise/frag_breaking.hpp>
#include <vise/game_call.hpp>
#include <vise/game_ui_runtime.hpp>
#include <vise/sprite_budget.hpp>
#include <vise/game_watchdog.hpp>
#include <vise/gps_route.hpp>
#include <vise/hud_hint.hpp>
#include <vise/interaction_text.hpp>
#include <vise/item_give.hpp>
#include <vise/law_natives.hpp>
#include <vise/log_history.hpp>
#include <vise/model_outfits.hpp>
#include <vise/native_items.hpp>
#include <vise/native_registry.hpp>
#include <vise/native_store.hpp>
#include <vise/native_stub.hpp>
#include <vise/native_tracer.hpp>
#include <vise/object_spawn.hpp>
#include <vise/spawn_intercept.hpp>
#include <vise/anim_pose.hpp>
#include <vise/item_catalog.hpp>
#include <vise/shop_catalog.hpp>
#include <vise/objective_text.hpp>
#include <vise/offline_core.hpp>
#include <vise/offline_plugin_manager.hpp>
#ifdef _WIN32
#  include "plugin_binary.hpp"
#endif
#include <vise/outfit_collections.hpp>
#include <vise/outfit_items.hpp>
#include <vise/ped_spawn.hpp>
#include <vise/pose_weapon_natives.hpp>
#include <vise/profile.hpp>
#include <vise/save_blob.hpp>
#include <vise/story_flow.hpp>
#include <vise/story_save_hold.hpp>
#include <vise/subtitle.hpp>
#include <vise/text_labels.hpp>
#include <vise/text_messages.hpp>
#include <vise/timecycle.hpp>
#include <vise/timecycle_vars.hpp>
#include <vise/tracked_spawn.hpp>
#include <vise/update_reminder.hpp>
#include <vise/vehicle_cosmetics_natives.hpp>
#include <vise/vehicle_create.hpp>
#include <vise/vehicle_durability.hpp>
#include <vise/vehicle_fit_guard.hpp>
#include <vise/vehicle_handling_natives.hpp>
#include <vise/vehicle_kits.hpp>
#include <vise/vehicle_part_params.hpp>
#include <vise/vehicle_shop_event.hpp>
#include <vise/weapon_tuning.hpp>
#include <vise/weather_wind_natives.hpp>
#include <vise_luau.h>
#include <vise_natives.hpp>
#include <vise_startup_vfs.h>
#include "call_site_hook.hpp"
#include "dev_bridge_platform.hpp"
#include "input_keys.hpp"
#include "input_pad.hpp"
#include "native_items_platform.hpp"
#include "overlay_ui.hpp"
#include "host_faults.hpp"
#include "pengvin_host.hpp"
#include "plugin_imgui_host.hpp"
#include "plugin_menu_registry.hpp"
#include "qol_platform.hpp"
#include "script_assets.hpp"
#include "script_fonts.hpp"
#include "spatial_audio.hpp"
#include "storage.hpp"
#include "hud_gradient.hpp"
#include "runtime_config.hpp"
#include "pengvin_host.hpp"
#include "phone_social_platform.hpp"
#include "save_blob_platform.hpp"
#include "script_tasks.hpp"
#include "pause_hold.hpp"
#include "plugin_folder.hpp"
#include "script_stand_in.hpp"
#include "story_observer.hpp"
#include "hud_replay.hpp"
#include "tick_pacing.hpp"
#include "title_code.hpp"
#include "unicode_rasterizer_platform.hpp"
#include "update_reminder_platform.hpp"
#include "vicehook_host_platform.hpp"
#include "vise_build_info.hpp"
#include "vise_menu_overlay_pengvin.hpp"
#include "vise_menu_platform.hpp"
#include "vise_profile_1_0_2_1.hpp"
#include "weapon_register_platform.hpp"

#include <algorithm>
#include <array>
#include <atomic>
#include <bit>
#include <chrono>
#include <cmath>
#include <cstddef>
#include <cstdint>
#include <cstdio>
#include <cstring>
#include <filesystem>
#include <fstream>
#include <memory>
#include <mutex>
#include <span>
#include <string>
#include <string_view>
#include <thread>
#include <unordered_map>
#include <unordered_set>
#include <utility>
#include <vector>
#ifdef _WIN32
#  include <windows.h>
#else
#  include <dlfcn.h>
#  include <unistd.h>
#endif

extern "C" {
vise_status_t vise_luau_plugin_init(const vise_host_api_v1* host, vise_plugin_info_v1* info);
void vise_luau_plugin_shutdown(const vise_host_api_v1* host);
// VISE Menu (upstream plugins/vise-menu), built in with renamed entry points.
vise_status_t vise_menu_plugin_init(const vise_host_api_v1* host, vise_plugin_info_v1* info);
void vise_menu_plugin_shutdown(const vise_host_api_v1* host);
const vise_menu_ext_v1* vise_menu_get_ext_v1_impl(void);
vise_status_t vise_console_plugin_init(const vise_host_api_v1* host, vise_plugin_info_v1* info);
void vise_console_plugin_shutdown(const vise_host_api_v1* host);
vise_status_t vise_textures_plugin_init(const vise_host_api_v1* host, vise_plugin_info_v1* info);
void vise_textures_plugin_shutdown(const vise_host_api_v1* host);
bool vise_textures_plugin_reload(void) noexcept;
// vise-vfs (upstream plugins/vise-vfs), built in with renamed entry points.
vise_status_t vise_vfs_plugin_init(const vise_host_api_v1* host, vise_plugin_info_v1* info);
void vise_vfs_plugin_shutdown(const vise_host_api_v1* host);
void vise_vfs_request_rescan(void);
vise_status_t vise_luau_watch_directory(vise_str_view_t directory);
vise_status_t vise_luau_set_ui_bridge(const vise_luau_ui_bridge_v1* bridge);
vise_status_t vise_luau_set_anim_pose_bridge(const vise_anim_pose_api_v1*);
vise_status_t vise_luau_set_shop_bridge(const vise_shop_catalog_api_v1*);
vise_status_t vise_luau_set_item_catalog_bridge(const vise_item_catalog_api_v1*);
vise_status_t vise_luau_set_spawn_bridge(const vise_spawn_intercept_api_v1* bridge);
vise_status_t vise_luau_set_gameui_bridge(const vise_gameui_api_v1* bridge);
vise_status_t vise_luau_dispatch_ui(int overlay_open);
// DevBridge exports of vise-luau and VISE Menu.
vise_status_t VISE_CALL vise_luau_dev_eval(const char* code, size_t code_len, uint32_t timeout_ms, char* out_json,
                                           size_t out_cap, size_t* out_len);
vise_status_t VISE_CALL vise_luau_dev_list_scripts(char* out_json, size_t out_cap, size_t* out_len);
vise_status_t VISE_CALL vise_luau_dev_reload(char* out_json, size_t out_cap, size_t* out_len);
vise_status_t VISE_CALL vise_luau_dev_status(vise_luau_dev_status_v1_t* out);
vise_status_t VISE_CALL vise_menu_dev_state(char* out_json, size_t out_cap, size_t* out_len);
vise_status_t VISE_CALL vise_menu_dev_action(const char* kind, const char* key);
}

namespace {

const pengvin_host_api_t* g_host = nullptr;
std::string g_scripts_dir;
std::unique_ptr<vise::core::SubtitleNative> g_subtitle_native;
std::unique_ptr<vise::core::CashNative> g_cash_native;
std::unique_ptr<vise::core::ObjectSpawnNative> g_object_spawn_native;
std::unique_ptr<vise::core::InteractionTextNative> g_interaction_text_native;
std::unique_ptr<vise::core::FragBreakingNative> g_frag_breaking_native;
std::unique_ptr<vise::core::PedSpawnNative> g_ped_spawn_native;
std::unique_ptr<vise::core::ItemGiveNative> g_item_give_native;
std::unique_ptr<vise::core::VehicleCreateNative> g_vehicle_create_native;
std::unique_ptr<vise::core::HudHintNative> g_hud_hint_native;
std::unique_ptr<vise::core::TextMessagesNative> g_text_messages_native;
std::unique_ptr<vise::core::OutfitCollectionsNative> g_outfit_collections_native;
std::unique_ptr<vise::core::OutfitItemsNative> g_outfit_items_native;
std::unique_ptr<vise::core::ModelOutfitsNative> g_model_outfits_native;
std::unique_ptr<vise::core::ObjectiveTextNative> g_objective_text_native;
std::unique_ptr<vise::core::GpsRouteNative> g_gps_route_native;
std::unique_ptr<vise::core::ClothingInventoryNative> g_clothing_native;
std::unique_ptr<vise::core::TrackedSpawnNative> g_tracked_spawn_native;
std::unique_ptr<vise::core::VehiclePartParamsNative> g_vehicle_part_params_native;
std::unique_ptr<vise::core::VehicleHandlingNativesState> g_vehicle_handling_native;
std::unique_ptr<vise::core::VehicleCosmeticsNativesState> g_vehicle_cosmetics_native;
std::unique_ptr<vise::core::EntityPoolsNative> g_entity_pools_native;
std::unique_ptr<vise::core::WeatherWindNativesState> g_weather_wind_native;
std::unique_ptr<vise::core::LawNativesState> g_law_natives_state;
std::unique_ptr<vise::core::DoorNativesState> g_door_natives_state;
std::unique_ptr<vise::core::PoseWeaponNativesState> g_pose_weapon_natives_state;
std::atomic<uint64_t> g_exec_check_image_base{0u};
std::atomic<uint32_t> g_exec_check_image_size{0u};
// Story Flow (upstream story_state), ticked from its own script observer on the story thread.
std::unique_ptr<vise::core::StoryFlow> g_story_flow;
uint64_t g_story_observer_handle = 0u;
vise::port::StoryObserverFilter g_story_observer_filter{};
// Upstream's g_in_story_tick (Story Flow's tick is under way on this thread) and
// g_active_script_thread (the script thread VISE's dispatch runs on), core_dll.cpp.
thread_local bool g_in_story_tick = false;
thread_local uintptr_t g_active_script_thread = 0u;
// Story save hold (upstream core_dll.cpp): the two save natives, watched through the host.
vise::core::StorySaveHold g_story_save_hold;
uint64_t g_story_save_operation_watch = 0u;
uint64_t g_story_autosave_watch = 0u;

using vise::port::TraceConfig;
using vise::port::load_runtime_config;

// vise.ini [tracer], read with the rest of vise.ini (runtime_config.hpp). The tracer is g_native_tracer below.
TraceConfig g_trace_config{};
// Never freed once its hook was in: a game thread may still be inside the detour.
vise::core::TimecycleVarsNative* g_timecycle_native = nullptr;
std::atomic<vise::core::TimecycleVarsNative*> g_timecycle_hooked{nullptr};
void* g_timecycle_site = nullptr;
void* g_timecycle_original = nullptr;
// Set by a fault inside the game's own code and kept for the whole process.
std::atomic<bool> g_outfit_collections_faulted{false};
std::atomic<bool> g_outfit_items_faulted{false};
std::atomic<bool> g_model_outfits_faulted{false};
std::atomic<bool> g_timecycle_faulted{false};
alignas(8) std::atomic<uint64_t> g_phone_field_gate{0};
struct PhoneFieldStack {
    std::array<void*, 16> cells{};
    std::size_t depth = 0;
};
thread_local PhoneFieldStack tls_phone_field_stack{};

extern "C" void VISE_GAME_CALL phone_field_noop(void*) noexcept {}

void phone_field_before(uintptr_t, pengvin_regs_t* regs) noexcept
{
    if (!regs || tls_phone_field_stack.depth >= tls_phone_field_stack.cells.size())
        return;
    tls_phone_field_stack.cells[tls_phone_field_stack.depth++] =
        reinterpret_cast<void*>(static_cast<uintptr_t>(regs->rcx));
}

void phone_field_after(uintptr_t, pengvin_regs_t*) noexcept
{
    if (tls_phone_field_stack.depth == 0)
        return;
    void* const cell = tls_phone_field_stack.cells[--tls_phone_field_stack.depth];
    vise::core::game_ui_phone_field_changed(cell, nullptr);
}
std::unique_ptr<vise::core::LogHistory> g_log_history;
std::unique_ptr<vise::core::NativeRegistry> g_native_registry;
// Created on first use only (vise.ini [tracer] enabled, or a plugin asking for the bridge): its ring is
// ~0.7 MB. Never freed once created, as Windows' g_tracer is a static: a plugin may keep the bridge's ctx.
std::mutex g_native_tracer_mutex;
std::unique_ptr<vise::core::NativeTracer> g_native_tracer_owner; // g_native_tracer_mutex
std::atomic<vise::core::NativeTracer*> g_native_tracer{nullptr};
std::unique_ptr<vise::offline::Core> g_core;
std::unique_ptr<vise::offline::Core::Plugin> g_luau_plugin;
vise::core::CoreConfig g_core_config{};
std::filesystem::path g_core_config_path;
vise::core::ScriptTickScheduler g_tick_scheduler{};
std::string g_pause_hook_failure_reason;
std::atomic<uint32_t> g_loaded_plugins{0u};
std::atomic<uint32_t> g_failed_plugins{0u};
std::unique_ptr<vise::offline::Core::Plugin> g_console_plugin;
std::atomic<bool> g_console_capture{false};
std::string g_data_dir;
std::string g_mod_dir;
std::atomic<bool> g_console_focus_held{false};
std::unique_ptr<vise::offline::Core::Plugin> g_textures_plugin;

std::unique_ptr<vise::core::GameUiRuntime> g_game_ui;
const vise_gameui_api_v1* g_real_game_ui_api = nullptr;
vise_gameui_api_v1 g_wrapped_game_ui_api{};
vise_gameui_api_v1 g_native_bridge_game_ui_api{};
const vise_gameui_api_v1* g_game_ui_api = nullptr;
const vise_gameui_api_v1* g_native_game_ui_api = nullptr;
std::unique_ptr<vise::offline::Core::Plugin> g_phone_folder_plugin;
std::vector<void*> g_game_ui_hooks;
// The host writes each original slot before publishing its detour. Keep it
// callable until the corresponding link has actually been removed.
std::vector<std::pair<void*, std::atomic<void*>*>> g_page_hooks;
// VISE's own trampoline to the title's text lookup: the one place a child plugin's detour may sit in front of.
std::atomic<void*> g_text_lookup_trampoline{nullptr};
std::atomic<void*> g_phone_peek_trampoline{nullptr};
std::atomic<uint64_t> g_tick_counter{0u};
// perf_budget() sorts every slot's samples, so it is read at most once a second; the tracker keeps
// counting hitches in between.
uint64_t g_last_logged_hitch_count = 0u;
uint64_t g_last_logged_severe_count = 0u;
std::chrono::steady_clock::time_point g_last_hitch_sample_at{};
std::chrono::steady_clock::time_point g_last_hitch_log_at{};
std::array<std::atomic<bool>, 256> g_host_key_latched{};
uint64_t g_script_observer_handle = 0u;

struct RecordedHudSprite {
    int32_t draw_order = 4;
    std::array<uint64_t, 15> args{};
};
const volatile uint32_t* g_real_frame_ptr = nullptr;
uintptr_t g_elected_thread_ptr = 0u;
vise::port::ScriptStandIn g_stand_in;
vise::port::PauseHold g_pause_hold; // script thread
uint64_t g_stand_in_observer_handle = 0u;
uintptr_t g_test_not_found = 0u;
void* g_sprite_handler_ptr = nullptr;
void* g_draw_order_handler_ptr = nullptr;
void* g_set_rt_handler_ptr = nullptr;
int32_t g_default_rt_id = -1;
bool g_in_non_default_rt = false;
int32_t g_cur_draw_order = 4;
uint32_t g_last_loader_frame = 0u;
uint32_t g_last_tick_real_frame = 0u;
uint32_t g_replayed_real_frame = 0u;
uint32_t g_saved_real_frame = 0u;
uint32_t g_obs_real_frame = 0u;
uint32_t g_obs_other_threads = 0u;
uint32_t g_replay_missed_count = 0u;
std::vector<RecordedHudSprite> g_tick_sprites;
std::vector<RecordedHudSprite> g_saved_hud_sprites;

bool pengvin_host_key_down(int vk) noexcept
{
    if (!g_host || vk < 0 || vk > 255)
        return false;
    if (g_host->input.window_focused && !g_host->input.window_focused())
        return false;
    if (g_host_key_latched[static_cast<std::size_t>(vk)].load(std::memory_order_acquire))
        return true;
    // Mouse keys (MOUSE1..MOUSE5) are the host's mouse buttons where it reports them (ABI 1.6).
    if (const uint32_t bit = vise_menu::platform::mouse_vk_bit(vk); bit != 0u && vise_menu::platform::mouse_buttons_known())
        return (vise_menu::platform::mouse_buttons() & bit) != 0u;
    return g_host->input.is_key_down && g_host->input.is_key_down(static_cast<uint8_t>(vk));
}

float apply_stick_deadzone(float v, float dz) noexcept
{
    const float a = std::fabs(v);
    if (a <= dz)
        return 0.0f;
    const float scaled = std::min(1.0f, (a - dz) / (1.0f - dz));
    return v < 0.0f ? -scaled : scaled;
}

bool pengvin_host_pad_poll(vise::luau::PadState& out) noexcept
{
    if (!g_host || !g_host->input.pad_state)
        return false;
    pengvin_pad_t pad{};
    if (!g_host->input.pad_state(0u, &pad)) {
        out = vise::luau::PadState{};
        return true;
    }
    out = vise::luau::PadState{};
    out.connected = true;
    uint32_t bits = 0u;
    if (pad.buttons & PENGVIN_PAD_DPAD_UP)        bits |= vise::luau::pad_dpad_up;
    if (pad.buttons & PENGVIN_PAD_DPAD_DOWN)      bits |= vise::luau::pad_dpad_down;
    if (pad.buttons & PENGVIN_PAD_DPAD_LEFT)      bits |= vise::luau::pad_dpad_left;
    if (pad.buttons & PENGVIN_PAD_DPAD_RIGHT)     bits |= vise::luau::pad_dpad_right;
    if (pad.buttons & PENGVIN_PAD_MENU)           bits |= vise::luau::pad_start;
    // With pad_extras the Back is the pad's own Back/View/Create/Share button, not the View PengVIn
    // also makes of the touchpad, and Guide and the touchpad are buttons of their own, as upstream reads them.
    if (const pengvin_host_api_t* extras_host = PENGVIN_VISE_HOST_WITH(input_more)) {
        const uint32_t extras = extras_host->input_more.pad_extras(extras_host->input_more.ctx, 0u);
        if (extras & PENGVIN_PAD_EXTRA_CREATE)    bits |= vise::luau::pad_back;
        if (extras & PENGVIN_PAD_EXTRA_GUIDE)     bits |= vise::luau::pad_guide;
        if (extras & PENGVIN_PAD_EXTRA_TOUCHPAD)  bits |= vise::luau::pad_touchpad;
    } else if (pad.buttons & PENGVIN_PAD_VIEW) {
        bits |= vise::luau::pad_back;
    }
    if (pad.buttons & PENGVIN_PAD_LEFT_THUMB)     bits |= vise::luau::pad_left_stick;
    if (pad.buttons & PENGVIN_PAD_RIGHT_THUMB)    bits |= vise::luau::pad_right_stick;
    if (pad.buttons & PENGVIN_PAD_LEFT_SHOULDER)  bits |= vise::luau::pad_left_shoulder;
    if (pad.buttons & PENGVIN_PAD_RIGHT_SHOULDER) bits |= vise::luau::pad_right_shoulder;
    if (pad.buttons & PENGVIN_PAD_A)              bits |= vise::luau::pad_a;
    if (pad.buttons & PENGVIN_PAD_B)              bits |= vise::luau::pad_b;
    if (pad.buttons & PENGVIN_PAD_X)              bits |= vise::luau::pad_x;
    if (pad.buttons & PENGVIN_PAD_Y)              bits |= vise::luau::pad_y;
    if (pad.left_trigger > 0.25f)                 bits |= vise::luau::pad_left_trigger;
    if (pad.right_trigger > 0.25f)                bits |= vise::luau::pad_right_trigger;
    out.buttons = bits;
    out.axes[vise::luau::pad_axis_lx] = apply_stick_deadzone(pad.left_x, 0.18f);
    out.axes[vise::luau::pad_axis_ly] = apply_stick_deadzone(pad.left_y, 0.18f);
    out.axes[vise::luau::pad_axis_rx] = apply_stick_deadzone(pad.right_x, 0.18f);
    out.axes[vise::luau::pad_axis_ry] = apply_stick_deadzone(pad.right_y, 0.18f);
    out.axes[vise::luau::pad_axis_lt] = std::clamp(pad.left_trigger, 0.0f, 1.0f);
    out.axes[vise::luau::pad_axis_rt] = std::clamp(pad.right_trigger, 0.0f, 1.0f);
    const pengvin_pad_vendor_t vendor =
        g_host->input.pad_vendor ? g_host->input.pad_vendor(0u) : PENGVIN_PAD_VENDOR_GENERIC;
    switch (vendor) {
    case PENGVIN_PAD_VENDOR_PLAYSTATION:
        out.type = vise::luau::PadType::DualSense;
        break;
    case PENGVIN_PAD_VENDOR_XBOX:
        out.type = vise::luau::PadType::Xbox;
        break;
    case PENGVIN_PAD_VENDOR_SWITCH:
        out.type = vise::luau::PadType::Nintendo;
        break;
    default:
        out.type = vise::luau::PadType::Generic;
        break;
    }
    out.backend = vise::luau::PadBackendKind::Sdl3;
    constexpr std::string_view kHostPadName = "PengVIn Gamepad";
    const std::size_t n = std::min(kHostPadName.size(), out.name.size() - 1u);
    std::memcpy(out.name.data(), kHostPadName.data(), n);
    out.name[n] = '\0';
    out.name_len = n;
    return true;
}

std::unique_ptr<vise::core::TextLabelsNative> g_text_labels;
bool g_text_labels_ready = false;

struct ChildPlugin {
    std::string name;
    std::filesystem::path plugin_dir;
    vise_plugin_entry_fn init_fn = nullptr;
    vise_plugin_shutdown_fn shutdown_fn = nullptr;
    shvi_plugin_load_fn shvi_load_fn = nullptr;
    shvi_plugin_unload_fn shvi_unload_fn = nullptr;
    // Declared before `session` so `session` stops and destroys while `shvi_bridge` is still alive.
    std::unique_ptr<vise::compat::ShviPluginBridge> shvi_bridge;
    std::unique_ptr<vise::offline::Core::Plugin> session;
    bool started = false;
};

std::mutex g_children_mutex;
std::vector<std::unique_ptr<ChildPlugin>> g_children;

// vise_core_set_input_capture (core_dll.cpp): while on, the keys an open plugin menu owns are kept from the
// game (Windows: Dx12ImGuiOverlay set_input_swallow + set_text_input_active). It does not touch the mouse or
// the cursor. The export carries no session, so the capture cannot name its owner; instead it is dropped
// when a child plugin faults after it was taken (a faulted plugin is quarantined and can no longer turn it
// off), and at shutdown.
std::atomic<bool> g_plugin_input_capture{false};
std::atomic<bool> g_capture_baseline_pending{false};
uint32_t g_capture_fault_baseline = 0u; // g_children_mutex
// Set while this thread holds g_children_mutex around plugin code (start_pending_children).
thread_local bool tls_in_children_lock = false;

uint32_t count_faulted_children_locked() noexcept
{
    uint32_t n = 0u;
    for (const auto& c : g_children) {
        if (c && c->session && c->session->faulted())
            ++n;
    }
    return n;
}

// Dx12ImGuiOverlay's swallow list with text input active: navigation keys and printable keys.
bool capture_swallows_vk(uint8_t vk) noexcept
{
    if ((vk >= '0' && vk <= '9') || (vk >= 'A' && vk <= 'Z'))
        return true;
    if (vk >= 0x60u && vk <= 0x69u) // VK_NUMPAD0..VK_NUMPAD9
        return true;
    if ((vk >= 0xBAu && vk <= 0xC0u) || (vk >= 0xDBu && vk <= 0xDEu)) // VK_OEM_1..3 (+ , - .), VK_OEM_4..7
        return true;
    switch (vk) {
    case 0x26u: case 0x28u: case 0x25u: case 0x27u: // arrows
    case 0x0Du: case 0x20u: case 0x09u:             // Enter, Space, Tab
    case 0x08u: case 0x1Bu:                         // Backspace, Escape
    case 0x21u: case 0x22u: case 0x24u: case 0x23u: // PgUp, PgDn, Home, End
        return true;
    default:
        return false;
    }
}

// Script thread, once per tick, only while a capture is on.
void check_plugin_input_capture() noexcept
{
    if (!g_plugin_input_capture.load(std::memory_order_acquire))
        return;
    std::scoped_lock lock(g_children_mutex);
    const uint32_t faulted = count_faulted_children_locked();
    if (g_capture_baseline_pending.exchange(false, std::memory_order_acq_rel)) {
        g_capture_fault_baseline = faulted;
        return;
    }
    if (faulted > g_capture_fault_baseline) {
        g_plugin_input_capture.store(false, std::memory_order_release);
        if (g_core)
            g_core->log(VISE_LOG_WARN,
                        "a native plugin faulted while plugin input capture was on; capture released");
    }
}
std::atomic<bool> g_luau_watching{false};
std::atomic<bool> g_overlay_open{false};
// Core::dispatch and Core::dispatch_ui share one unlocked "dispatching" flag. Ticks run on the script thread and the
// overlay on the render thread, so whichever runs holds this. The overlay only tries it: a frame without the tabs
// beats a frame that waits for a script.
std::recursive_mutex g_dispatch_mutex;

// The mouse, from the input thread to the overlay's next frame.
std::atomic<bool> g_mouse_down{false};
// All three buttons (left 1, right 2, middle 4) for the plugins' ImGui context; pressed since its last frame.
std::atomic<uint8_t> g_mouse_buttons_down{0u};
std::atomic<uint8_t> g_mouse_buttons_pressed{0u};
std::atomic<bool> g_mouse_pressed{false};
std::atomic<int32_t> g_mouse_wheel{0};
// Navigation keys latched from the input thread for the overlay's next frame.
std::atomic<uint32_t> g_ui_nav_keys{0u};
constexpr uint32_t kUiNavTab      = 1u << 0u;
constexpr uint32_t kUiNavShiftTab = 1u << 1u;
constexpr uint32_t kUiNavUp       = 1u << 2u;
constexpr uint32_t kUiNavDown     = 1u << 3u;
constexpr uint32_t kUiNavLeft     = 1u << 4u;
constexpr uint32_t kUiNavRight    = 1u << 5u;
constexpr uint32_t kUiNavEnter    = 1u << 6u;
constexpr uint32_t kUiNavSpace    = 1u << 7u;
// Only while a slider's text field is open (g_ui_text_edit).
constexpr uint32_t kUiNavEscape    = 1u << 8u;
constexpr uint32_t kUiNavHome      = 1u << 9u;
constexpr uint32_t kUiNavEnd       = 1u << 10u;
constexpr uint32_t kUiNavDelete    = 1u << 11u;
constexpr uint32_t kUiNavSelectAll = 1u << 12u;
// On while a script slider's text field is open: typed text goes to it and the game gets no keyboard.
std::atomic<bool> g_ui_text_edit{false};

// PengVIn's typed-text calls (input_ext), or null on a host whose table stops before them.
const pengvin_input_ext_api_t* host_text_input() noexcept
{
    if (!g_host || g_host->size < offsetof(pengvin_host_api_t, input_ext) + sizeof(pengvin_input_ext_api_t))
        return nullptr;
    const pengvin_input_ext_api_t* t = &g_host->input_ext;
    return t->set_want_text && t->drain_typed ? t : nullptr;
}
// On while the player has clicked into a script window: the navigation keys go to it (and not to VISE Menu).
std::atomic<bool> g_ui_keyboard_focus{false};
// On while the open overlay shows something to click: the cursor is shown and the game gets no mouse.
std::atomic<bool> g_ui_capture{false};
std::mutex g_ui_capture_mutex;
std::atomic<uint64_t> g_overlay_seen_tick{0u};
constexpr uint64_t kUiCaptureMaxSilentTicks = 60u;

void set_ui_capture(bool on) noexcept
{
    std::scoped_lock lock(g_ui_capture_mutex);
    if (g_ui_capture.load(std::memory_order_acquire) == on)
        return;
    g_ui_capture.store(on, std::memory_order_release);
    if (!on) {
        g_mouse_down.store(false, std::memory_order_release);
        g_mouse_pressed.store(false, std::memory_order_release);
        g_mouse_buttons_down.store(0u, std::memory_order_release);
        g_mouse_buttons_pressed.store(0u, std::memory_order_release);
        g_mouse_wheel.store(0, std::memory_order_release);
    }
    if (g_host && g_host->input.set_cursor_visible)
        g_host->input.set_cursor_visible(g_host->input.ctx, on);
}

pengvin_utf8_t pv_utf8(std::string_view sv) noexcept
{
    return pengvin_utf8_t{reinterpret_cast<const uint8_t*>(sv.data()), sv.size()};
}

uint8_t map_log_level(vise_log_level_t lvl) noexcept
{
    switch (lvl) {
    case VISE_LOG_ERROR: return PENGVIN_LOG_ERROR;
    case VISE_LOG_WARN:  return PENGVIN_LOG_WARN;
    case VISE_LOG_INFO:  return PENGVIN_LOG_INFO;
    default:             return PENGVIN_LOG_DEBUG;
    }
}

// mod.toml's version, written by build.rs.
constexpr const char* kVisePortVersion = VISE_MOD_VERSION;

const char* log_level_name(vise_log_level_t lvl) noexcept
{
    switch (lvl) {
    case VISE_LOG_TRACE: return "trace";
    case VISE_LOG_DEBUG: return "debug";
    case VISE_LOG_INFO:  return "info";
    case VISE_LOG_WARN:  return "warn";
    case VISE_LOG_ERROR: return "error";
    default:             return "info";
    }
}

const char* game_tick_name(vise::core::GameTick mode) noexcept
{
    return mode == vise::core::GameTick::fixed ? "fixed" : "frame";
}

vise::core::CoreConfigResult load_pengvin_core_config(
    std::string_view scripts_dir, std::filesystem::path& loaded_path, TraceConfig& trace) noexcept
{
    loaded_path.clear();
    trace = TraceConfig{};
    vise::core::CoreConfigResult result{};
    if (!scripts_dir.empty()) {
        const std::filesystem::path normalized = std::filesystem::path(scripts_dir).lexically_normal();
        const std::array<std::filesystem::path, 2> candidates = {
            normalized.parent_path() / "vise.ini",
            normalized / "vise.ini",
        };
        for (const auto& candidate : candidates) {
            if (candidate.empty())
                continue;
            TraceConfig candidate_trace{};
            vise::core::CoreConfigResult loaded{};
            try {
                loaded = load_runtime_config(candidate, candidate_trace);
            } catch (...) {
                continue;
            }
            if (loaded.file_found) {
                loaded_path = candidate;
                result = std::move(loaded);
                trace = std::move(candidate_trace);
                break;
            }
        }
    }
    vise::core::apply_dev_bridge_env_overrides(result.config);
    return result;
}

std::string format_config_summary(const vise::core::CoreConfig& cfg)
{
    return std::string("log_level=") + log_level_name(cfg.min_log_level) +
           " game_tick=" + game_tick_name(cfg.game_tick) +
           " tick_hz=" + std::to_string(cfg.tick_hz) +
           " overlay=" + (cfg.enable_overlay ? "on" : "off") +
           " luau_watch=" + (cfg.enable_luau_watch ? "on" : "off") +
           " text_labels=" + std::to_string(cfg.text_label_max_overrides) + "/" +
           std::to_string(cfg.text_label_store_kib) + "KiB" +
           // Read as upstream does; PengVIn gives VISE its pads itself, so there is no GameInput to fall back to.
           " game_input_fallback=" +
           std::string(vise::core::game_input_fallback_mode_name(cfg.game_input_fallback)) +
           (!cfg.game_ui_phone ? " game_ui_phone=false" : "") +
           (!cfg.game_ui_text ? " game_ui_text=false" : "") +
           (cfg.hide_cursor ? " hide_cursor=true" : "") +
           (cfg.auto_skip_intro ? " auto_skip_intro=true" : "") +
           " update_reminder=" + (cfg.update_reminder ? "true" : "false") +
           (cfg.dev_bridge_enabled
                ? (" dev_bridge=127.0.0.1:" + std::to_string(cfg.dev_bridge_port) +
                   (cfg.dev_bridge_token.empty() ? "" : " dev_bridge_auth=bearer"))
                : "");
}

std::string format_hex_u64(uint64_t value)
{
    char buf[32]{};
    std::snprintf(buf, sizeof(buf), "0x%llx", static_cast<unsigned long long>(value));
    return std::string(buf);
}

// The 1.0.2.1 executable's COFF timestamp: the one build this port's RVAs are for (checked the same way
// wherever the port touches game code).
constexpr uint32_t kTargetImageTimestamp = 0x6AF783D4u;

bool host_image_matched(const pengvin_host_api_t* host) noexcept
{
    return host && host->title_base != 0u && host->title_timestamp == kTargetImageTimestamp;
}

// Every line VISE writes goes to the history; the DevBridge keeps each line's time, as core_dll.cpp's log().
void append_log_history(vise_log_level_t level, std::string_view text) noexcept
{
    if (!g_log_history)
        return;
    const uint64_t previous = g_log_history->last_sequence();
    vise::port::dev_bridge_note_log(previous, g_log_history->append(level, text));
}

// The runtime's own startup lines. Windows writes these with CoreRuntime::log, which no log_level hides
// (log_level filters plugin messages only), so they bypass vise_log_sink's filter here too.
void log_unfiltered(vise_log_level_t level, const std::string& text) noexcept
{
    append_log_history(level, text);
    if (g_host && g_host->log)
        g_host->log(g_host->ctx, map_log_level(level), pv_utf8(text));
}

void log_startup_header(const vise::core::CoreConfigResult& cfg_result,
                        const std::filesystem::path& cfg_path,
                        const pengvin_host_api_t* host) noexcept
{
    try {
        log_unfiltered(VISE_LOG_INFO,
                       std::string("VISE ") + kVisePortVersion + " (ABI " +
                           std::to_string(VISE_ABI_MAJOR) + "." + std::to_string(VISE_ABI_MINOR) +
                           ") starting on PengVIn");
        if (!cfg_result.ok) {
            // parse_core_config keeps every good line when a key line is bad; only a bad section header
            // drops the whole file. Either way the summary below is what is in force.
            log_unfiltered(VISE_LOG_WARN,
                           "problem in '" + cfg_path.string() + "' (" + cfg_result.error +
                               "); using: " + format_config_summary(g_core_config));
        } else if (cfg_result.file_found) {
            log_unfiltered(VISE_LOG_INFO,
                           "loaded config from '" + cfg_path.string() + "': " +
                               format_config_summary(g_core_config));
        } else {
            log_unfiltered(VISE_LOG_INFO,
                           "vise.ini not found; using defaults: " + format_config_summary(g_core_config));
        }
        if (host_image_matched(host)) {
            log_unfiltered(VISE_LOG_INFO,
                           "matched target image: build='1.0.2.1' base=" + format_hex_u64(host->title_base) +
                               " image_size=" + std::to_string(host->title_image_size) +
                               " coff_timestamp=" + format_hex_u64(host->title_timestamp));
        } else {
            log_unfiltered(VISE_LOG_WARN,
                           "no matched target image (timestamp=" +
                               format_hex_u64(host ? host->title_timestamp : 0u) +
                               "; this port knows build 1.0.2.1, timestamp=" +
                               format_hex_u64(kTargetImageTimestamp) + ")");
        }
    } catch (...) {
    }
}

void vise_log_sink(void*, vise_log_level_t level, vise_str_view_t msg) noexcept
{
    if (static_cast<int>(level) < static_cast<int>(g_core_config.min_log_level))
        return;
    append_log_history(level, std::string_view(msg.data ? msg.data : "", msg.len));
    if (g_host && g_host->log) {
        g_host->log(g_host->ctx, map_log_level(level),
                    pengvin_utf8_t{reinterpret_cast<const uint8_t*>(msg.data), msg.len});
    }
}

void log_msg(vise_log_level_t level, std::string_view text) noexcept
{
    if (static_cast<int>(level) < static_cast<int>(g_core_config.min_log_level))
        return;
    if (g_core) {
        g_core->log(level, std::string(text));
    } else if (g_host && g_host->log) {
        g_host->log(g_host->ctx, map_log_level(level), pv_utf8(text));
    }
}

// Caller holds g_dispatch_mutex. One snapshot a second at most; one line per 10 s at most (upstream's
// note_perf_hitch rate), counting every hitch since the last line.
void log_perf_hitches(std::chrono::steady_clock::time_point now) noexcept
{
    if (!g_core)
        return;
    if (g_last_hitch_sample_at.time_since_epoch().count() != 0 &&
        now - g_last_hitch_sample_at < std::chrono::seconds(1))
        return;
    if (g_last_hitch_log_at.time_since_epoch().count() != 0 &&
        now - g_last_hitch_log_at < std::chrono::seconds(10))
        return;
    g_last_hitch_sample_at = now;
    try {
        const auto perf = g_core->perf_budget();
        if (perf.frame_hitch_count <= g_last_logged_hitch_count)
            return;
        const uint64_t hitches = perf.frame_hitch_count - g_last_logged_hitch_count;
        const bool severe = perf.frame_severe_count > g_last_logged_severe_count;
        g_last_logged_hitch_count = perf.frame_hitch_count;
        g_last_logged_severe_count = perf.frame_severe_count;
        g_last_hitch_log_at = now;
        std::string line = "perf: " + std::to_string(hitches) + " hitch(es) since last report";
        if (perf.last_hitch[0] != '\0')
            line += std::string(", latest: ") + perf.last_hitch;
        log_msg(severe ? VISE_LOG_WARN : VISE_LOG_INFO, line);
    } catch (...) {
    }
}

void log_game_ui_message(void*, const char* text) noexcept
{
    if (!text || !*text)
        return;
    log_msg(VISE_LOG_INFO, text);
}

void log_text_labels_fault(const char* step, const void*, const vise::core::FaultReport& report) noexcept
{
    char buf[256]{};
    vise::core::format_fault_report_into(report, buf, sizeof(buf));
    std::string msg = std::string(vise::core::text_label_set_native_name) + ": game " +
                      (step ? step : "call") + " faulted (" + buf + "); text labels disabled";
    log_msg(VISE_LOG_WARN, msg);
}

bool has_valid_title_thread() noexcept
{
    return g_host && g_host->natives.on_script_thread && g_host->natives.on_script_thread();
}

// Whether the title finds the script whose thread is current (CTheScripts::GetCurrentGtaScriptHandler). While a save
// loads it may not, and some scripts it never finds. The natives that ask for that script (BLIP_ADD_FOR_COORDS) then read
// through null, which ends a plugin's script for the rest of the run, or the game. A title without the known function
// answers true.
bool title_finds_script() noexcept
{
    constexpr uintptr_t kRvaCurrentScriptHandler = 0x00A54D90u;
    static constexpr uint8_t kPrologue[] = {0x56, 0x48, 0x83, 0xEC, 0x30, 0x48, 0x8D, 0x74, 0x24, 0x2C};
    static const uintptr_t entry = []() noexcept -> uintptr_t {
        const uintptr_t base = g_host ? static_cast<uintptr_t>(g_host->title_base) : 0u;
        if (base == 0u)
            return 0u;
        const uintptr_t at = base + kRvaCurrentScriptHandler;
        return std::memcmp(reinterpret_cast<const void*>(at), kPrologue, sizeof(kPrologue)) == 0 ? at : 0u;
    }();
    if (entry == 0u)
        return true;
    if (!has_valid_title_thread())
        return false;
    using CurrentHandlerFn = uintptr_t(VISE_GAME_CALL*)();
    return reinterpret_cast<CurrentHandlerFn>(entry)() != 0u;
}

bool has_valid_title_script() noexcept
{
    if (!has_valid_title_thread())
        return false;
    if (g_host->natives.script_thread)
        return g_host->natives.script_thread() != 0;
    return true;
}

extern "C" void VISE_GAME_CALL pengvin_phone_peek_detour(void* cell) noexcept
{
    vise::core::game_ui_phone_peek_message(cell, &g_phone_peek_trampoline);
}

// ---- Native tracer (vise_core_get_native_tracer_bridge) ----

// Every name the native maps give (core_dll.cpp known_native_names), handler or not. Filled at init
// (register_native_maps, native_plugins.inc).
vise::core::NativeTracer::Names g_native_map_names;

// Creates and configures the tracer the first time it is needed, as core_dll.cpp configures g_tracer at
// bootstrap: names from the native registry, the trace file under the mod's data dir (Windows: VISE's root
// dir), and vise.ini's [tracer] flags. PengVIn has no game script-dispatch hook, so the hook control is null
// (stats report game_hook_active = 0) and only calls made by mods are recorded.
vise::core::NativeTracer* ensure_native_tracer() noexcept
{
    if (auto* existing = g_native_tracer.load(std::memory_order_acquire))
        return existing;
    try {
        std::scoped_lock lock(g_native_tracer_mutex);
        if (auto* existing = g_native_tracer.load(std::memory_order_acquire))
            return existing;
        if (!g_native_tracer_owner)
            g_native_tracer_owner = std::make_unique<vise::core::NativeTracer>();
        auto& tracer = *g_native_tracer_owner;
        vise::core::NativeTracer::Names names = g_native_map_names;
        if (g_native_registry) {
            g_native_registry->for_each_named_native([&names](uint64_t hash, std::string_view name) {
                names.emplace(hash, std::string(name));
            });
        }
        std::filesystem::path file;
        if (!g_data_dir.empty())
            file = std::filesystem::path(g_data_dir) / g_trace_config.file;
        tracer.set_enabled(false);
        tracer.clear_records();
        tracer.clear_filters();
        tracer.set_flags(g_trace_config.unnamed_only, true, true, 0u);
        tracer.configure(std::move(names), file, nullptr);
        tracer.set_enabled(g_trace_config.enabled);
        g_native_tracer.store(&tracer, std::memory_order_release);
        return &tracer;
    } catch (...) {
        return nullptr;
    }
}

// A mod's native call that reached the game and returned, as core_dll.cpp's live native trampoline records it
// (source VISE_MOD, first four args, first result; a call that faulted is not recorded).
void trace_mod_native_call(uint64_t hash, const vise::core::NativeCallContext& ctx, uint64_t result) noexcept
{
    auto* tracer = g_native_tracer.load(std::memory_order_acquire);
    if (!tracer || !tracer->is_enabled() || hash == 0u)
        return;
    vise_native_trace_event_v1 event{};
    event.hash = hash;
    event.source = VISE_NATIVE_TRACE_VISE_MOD;
    event.arg_count = ctx.arg_count;
    std::copy_n(ctx.args.begin(), 4, event.args);
    event.result = result;
    tracer->record_event(event);
}

// Handler address -> native hash for the title natives VISE calls directly (invoke_direct_title_native's
// user pointer), filled once at init before any mod runs.
std::unordered_map<const void*, uint64_t> g_direct_native_hashes;

// ---- NativeRegistry host fallback -> PengVIn HostApi.natives ----

bool native_exists_cb(void*, uint64_t hash) noexcept
{
    return g_host && g_host->natives.exists && g_host->natives.exists(hash);
}

uint64_t native_resolve_cb(void*, std::string_view name) noexcept
{
    if (!g_host || !g_host->natives.resolve)
        return 0;
    return g_host->natives.resolve(pv_utf8(name));
}

vise_status_t native_invoke_cb(void*, uint64_t hash, vise::core::NativeCallContext& ctx) noexcept
{
    if (!g_host || !g_host->natives.invoke)
        return VISE_ERR_UNAVAILABLE;
    uint64_t ret[4] = {};
    const bool ok = g_host->natives.invoke(hash, ctx.args.data(), ctx.arg_count, ret, 4);
    if (!ok) // no such native; or it faulted, PengVIn turned it off after its third fault, or this is the wrong thread
        return g_host->natives.exists && g_host->natives.exists(hash) ? VISE_ERR_INTERNAL : VISE_ERR_NOT_FOUND;
    if (hash == 0x92C93F43E72CA7D7ull) {
        g_default_rt_id = static_cast<int32_t>(ret[0]);
    } else if (hash == 0xD72A98A81AAF321Eull && ctx.arg_count >= 1u) {
        const int32_t rt = static_cast<int32_t>(ctx.args[0]);
        g_in_non_default_rt = (g_default_rt_id >= 0) ? (rt != g_default_rt_id) : (rt > 1);
    } else if (hash == 0xE374C7EB303387C6ull && ctx.arg_count >= 1u) {
        g_cur_draw_order = static_cast<int32_t>(ctx.args[0]);
    }
    ctx.return_count = 4;
    for (int i = 0; i < 4; ++i)
        ctx.returns[i] = ret[i];
    trace_mod_native_call(hash, ctx, ret[0]);
    return VISE_OK;
}

// ---- Extended-prologue title natives (cmp [rcx+0x10], 0 at offset 24..95) ----
// Multi-float handlers (such as GRAPHICS::_DRAW_SCRIPT_SPRITE_WITH_UV, 15 args) save
// XMM registers before checking argc, placing `cmp dword ptr [rcx+0x10], 0` past
// pengvin-loader's 24-byte handler_shape window. Discover and register them safely here.

struct TitleNativeContext {
    uint64_t* args;
    uint64_t* ret;
    int32_t argc;
    uint32_t retc;
};

struct DirectNativeThunkCtx {
    void (VISE_GAME_CALL *handler)(TitleNativeContext*);
    TitleNativeContext* native_ctx;
};

void direct_native_thunk(void* user)
{
    auto* c = static_cast<DirectNativeThunkCtx*>(user);
    c->handler(c->native_ctx);
}

vise_status_t invoke_direct_title_native(void* user, vise::core::NativeCallContext& ctx) noexcept
{
    if (!user || !has_valid_title_thread())
        return VISE_ERR_UNAVAILABLE;
    if (ctx.arg_count > 32u)
        return VISE_ERR_INVALID_ARG;
    const bool is_hud_sprite =
        (user == g_sprite_handler_ptr && !g_in_non_default_rt && ctx.arg_count == 15u);
    if (is_hud_sprite && g_tick_sprites.size() < vise::port::kMaxHudSprites) {
        RecordedHudSprite rec{};
        rec.draw_order = g_cur_draw_order;
        for (uint32_t i = 0; i < 15u; ++i)
            rec.args[i] = ctx.args[i];
        g_tick_sprites.push_back(rec);
    }
    if (is_hud_sprite && g_real_frame_ptr && g_replayed_real_frame != 0u &&
        g_replayed_real_frame == *g_real_frame_ptr) {
        ctx.return_count = 4u;
        for (int i = 0; i < 4; ++i)
            ctx.returns[i] = 0u;
        return VISE_OK;
    }
    alignas(32) uint64_t args[32]{};
    alignas(32) uint64_t ret[16]{};
    for (uint32_t i = 0; i < ctx.arg_count; ++i)
        args[i] = ctx.args[i];
    TitleNativeContext nctx{args, ret, static_cast<int32_t>(ctx.arg_count), 4u};
    DirectNativeThunkCtx thunk{
        reinterpret_cast<void (VISE_GAME_CALL *)(TitleNativeContext*)>(user),
        &nctx,
    };
    const auto fault = vise::core::invoke_guarded(direct_native_thunk, &thunk);
    if (fault.faulted)
        return VISE_ERR_INTERNAL;
    ctx.return_count = 4u;
    for (int i = 0; i < 4; ++i)
        ctx.returns[i] = ret[i];
    if (g_native_tracer.load(std::memory_order_relaxed)) {
        const auto it = g_direct_native_hashes.find(user);
        trace_mod_native_call(it == g_direct_native_hashes.end() ? 0u : it->second, ctx, ret[0]);
    }
    return VISE_OK;
}

void replay_saved_hud_sprites_now() noexcept
{
    if (!g_sprite_handler_ptr || g_saved_hud_sprites.empty())
        return;
    alignas(32) uint64_t args[32]{};
    alignas(32) uint64_t ret[16]{};

    if (g_set_rt_handler_ptr && g_default_rt_id >= 0) {
        args[0] = static_cast<uint64_t>(static_cast<uint32_t>(g_default_rt_id));
        TitleNativeContext nctx{args, ret, 1, 4u};
        DirectNativeThunkCtx thunk{
            reinterpret_cast<void (VISE_GAME_CALL *)(TitleNativeContext*)>(g_set_rt_handler_ptr),
            &nctx,
        };
        (void)vise::core::invoke_guarded(direct_native_thunk, &thunk);
    }

    auto* sprite_fn =
        reinterpret_cast<void (VISE_GAME_CALL *)(TitleNativeContext*)>(g_sprite_handler_ptr);
    auto* order_fn =
        reinterpret_cast<void (VISE_GAME_CALL *)(TitleNativeContext*)>(g_draw_order_handler_ptr);
    int32_t last_order = -1;
    for (const auto& s : g_saved_hud_sprites) {
        if (order_fn && s.draw_order != last_order) {
            args[0] = static_cast<uint64_t>(static_cast<uint32_t>(s.draw_order));
            TitleNativeContext octx{args, ret, 1, 4u};
            DirectNativeThunkCtx othunk{order_fn, &octx};
            (void)vise::core::invoke_guarded(direct_native_thunk, &othunk);
            last_order = s.draw_order;
        }
        for (std::size_t i = 0; i < 15u; ++i)
            args[i] = s.args[i];
        TitleNativeContext nctx{args, ret, 15, 4u};
        DirectNativeThunkCtx thunk{sprite_fn, &nctx};
        const auto fault = vise::core::invoke_guarded(direct_native_thunk, &thunk);
        if (fault.faulted)
            break;
    }
    if (order_fn && last_order != -1 && last_order != 4) {
        args[0] = 4u;
        TitleNativeContext octx{args, ret, 1, 4u};
        DirectNativeThunkCtx othunk{order_fn, &octx};
        (void)vise::core::invoke_guarded(direct_native_thunk, &othunk);
    }
}

// Upstream's script-thread hook runs Story Flow's tick on each interpreter visit while a request
// is pending; PengVIn's script observer is that visit here. True keeps the observer called.
bool story_observer_tick(uintptr_t, uintptr_t thread, uint32_t loader_frame) noexcept
{
    if (!g_story_flow || !g_story_flow->pending()) {
        g_story_observer_filter.reset();
        return false;
    }
    // VM calls of the tick reenter the interpreter: those visits do no story work.
    if (thread != 0u && !g_in_story_tick) {
        const uint32_t frame = g_real_frame_ptr ? *g_real_frame_ptr : loader_frame;
        if (!g_story_observer_filter.is_non_story(thread, frame)) {
            g_in_story_tick = true;
            const bool rejected_non_story = g_story_flow->tick_probe(thread);
            g_in_story_tick = false;
            if (rejected_non_story)
                g_story_observer_filter.note_non_story(thread, frame);
        }
    }
    const bool still_pending = g_story_flow->pending();
    if (!still_pending)
        g_story_observer_filter.reset();
    return still_pending;
}

// Upstream's save blob install (core_dll.cpp), with the host's saves API under it.
void init_save_blob() noexcept
{
    if (!g_core_config.enable_save_blob) {
        log_msg(VISE_LOG_INFO, "save blob disabled by vise.ini (enable_save_blob = false)");
    } else if (const char* refused = vise::core::install_save_blob(
                   g_host ? g_host->title_base : 0u, [](bool warn, const char* line) {
                       log_msg(warn ? VISE_LOG_WARN : VISE_LOG_INFO, line ? line : "");
                   })) {
        log_msg(VISE_LOG_WARN, std::string("save blob not installed: ") + refused);
    } else {
        log_msg(VISE_LOG_INFO, "save blob installed (story saves carry the scripts' blobs)");
    }
}

// Upstream's hold_story_save: while a hold is up, a story save the scripts ask for is answered as
// accepted and queued for replay_held_story_saves. Runs before the native, on the script thread.
bool hold_story_save(uintptr_t, uint64_t hash, const uint64_t* args, uint32_t argc, uint64_t* results) noexcept
{
    unsigned index = 2;
    if (!results)
        return false;
    if (hash == vise::natives::MISC::_PLM_QUEUE_SAVEGAME_OPERATION) {
        if (argc != 1 || !args)
            return false;
        const uint32_t op = static_cast<uint32_t>(args[0]);
        if (op > 1)
            return false;
        index = op;
    } else if (argc != 0) {
        return false;
    }
    if (!g_story_save_hold.intercept(index))
        return false;
    results[0] = 1;
    return true;
}

// Upstream arms the hold on the two save natives once both are found; here once the host watches
// them (mod ABI 1.6 native_watch).
void init_story_save_hold() noexcept
{
    const pengvin_host_api_t* host = PENGVIN_VISE_HOST_WITH(native_watch);
    if (!host || !host->native_watch.watch)
        return;
    const auto watch = [host](uint64_t hash) {
        pengvin_native_watch_desc_t desc{};
        desc.size = sizeof(desc);
        desc.hash = hash;
        desc.pre = &hold_story_save;
        return host->native_watch.watch(host->native_watch.ctx, &desc);
    };
    g_story_save_operation_watch = watch(vise::natives::MISC::_PLM_QUEUE_SAVEGAME_OPERATION);
    g_story_autosave_watch = watch(vise::natives::MISC::_REQUEST_SCRIPT_SAVE);
    const uint32_t supported =
        (g_story_save_operation_watch ? 3u : 0u) | (g_story_autosave_watch ? 4u : 0u);
    if (supported)
        g_story_save_hold.enable(supported);
}

void stop_story_save_hold() noexcept
{
    g_story_save_hold.enable(0);
    const pengvin_host_api_t* host = PENGVIN_VISE_HOST_WITH(native_watch);
    for (uint64_t* handle : {&g_story_save_operation_watch, &g_story_autosave_watch}) {
        if (*handle != 0u && host && host->native_watch.unwatch)
            (void)host->native_watch.unwatch(host->native_watch.ctx, *handle);
        *handle = 0u;
    }
}

// Upstream's replay_held_story_saves: after the scripts' tick, each held save is asked for again
// once the hold is over, until the game takes it (or 10 s pass).
void replay_held_story_saves() noexcept
{
    if (!g_story_save_hold.enabled() || !g_host || !g_host->natives.invoke)
        return;
    g_story_save_hold.tick([](unsigned index) {
        uint64_t args[1] = {index};
        uint64_t results[4] = {};
        const uint64_t hash = index < 2 ? vise::natives::MISC::_PLM_QUEUE_SAVEGAME_OPERATION
                                        : vise::natives::MISC::_REQUEST_SCRIPT_SAVE;
        return g_host->natives.invoke(hash, index < 2 ? args : nullptr, index < 2 ? 1u : 0u, results, 4) &&
               results[0] != 0;
    });
}

bool script_observer_tick(uintptr_t, uintptr_t thread, uint32_t loader_frame) noexcept
{
    if (g_elected_thread_ptr == 0u || !g_sprite_handler_ptr)
        return false;
    const uint32_t real_frame = g_real_frame_ptr ? *g_real_frame_ptr : loader_frame;
    // PengVIn 0.3.2+ (mod ABI 1.8, exposing `files`) filters engine-job script calls before invoking
    // observers; older hosts (0.3.1, ABI 1.6) do not, so limit fallback replays there to the elected thread.
    const bool allow_other_threads = PENGVIN_VISE_HOST_WITH(files) != nullptr;
    const vise::port::HudObserverResult action = vise::port::step_hud_observer(
        {real_frame, loader_frame, g_last_tick_real_frame, g_last_loader_frame, g_replayed_real_frame,
         thread == g_elected_thread_ptr, allow_other_threads, !g_saved_hud_sprites.empty()},
        g_obs_real_frame, g_obs_other_threads);
    if (action.replay) {
        g_replayed_real_frame = real_frame;
        ++g_replay_missed_count;
        replay_saved_hud_sprites_now();
    }
    return action.keep_unlatched;
}

struct ExtendedNativeScanCtx {
    uint64_t base = 0u;
    uint32_t image_size = 0u;
    std::vector<std::pair<uint64_t, uint32_t>> found;
};

void scan_extended_natives_thunk(void* user)
{
    auto& ctx = *static_cast<ExtendedNativeScanCtx*>(user);
    const auto* img = reinterpret_cast<const uint8_t*>(static_cast<uintptr_t>(ctx.base));
    if (ctx.image_size < 0x1000u || img[0] != 'M' || img[1] != 'Z')
        return;
    uint32_t pe = 0;
    std::memcpy(&pe, img + 0x3Cu, sizeof(pe));
    if (pe + 24u > ctx.image_size || std::memcmp(img + pe, "PE\0\0", 4) != 0)
        return;
    uint16_t nsec = 0, opt_sz = 0;
    std::memcpy(&nsec, img + pe + 6u, sizeof(nsec));
    std::memcpy(&opt_sz, img + pe + 20u, sizeof(opt_sz));
    const uint32_t sec_off = pe + 24u + opt_sz;
    if (sec_off + static_cast<uint32_t>(nsec) * 40u > ctx.image_size)
        return;

    uint32_t text_va = 0, text_sz = 0, pdata_va = 0, pdata_sz = 0;
    for (uint16_t i = 0; i < nsec; ++i) {
        const uint8_t* sh = img + sec_off + i * 40u;
        uint32_t vsz = 0, va = 0;
        std::memcpy(&vsz, sh + 8u, 4);
        std::memcpy(&va, sh + 12u, 4);
        if (std::memcmp(sh, ".text\0\0\0", 8) == 0) {
            text_va = va;
            text_sz = vsz;
        } else if (std::memcmp(sh, ".pdata\0\0", 8) == 0) {
            pdata_va = va;
            pdata_sz = vsz;
        }
    }
    if (!text_va || !text_sz || !pdata_va || !pdata_sz ||
        text_va + text_sz > ctx.image_size || pdata_va + pdata_sz > ctx.image_size) {
        return;
    }

    struct FuncRange {
        uint32_t begin;
        uint32_t end;
    };
    const std::size_t nfuncs = pdata_sz / 12u;
    std::vector<FuncRange> funcs;
    funcs.reserve(nfuncs);
    for (std::size_t i = 0; i < nfuncs; ++i) {
        uint32_t b = 0, e = 0;
        std::memcpy(&b, img + pdata_va + i * 12u, 4);
        std::memcpy(&e, img + pdata_va + i * 12u + 4u, 4);
        if (b < e)
            funcs.push_back({b, e});
    }
    if (funcs.empty())
        return;

    // Collect unique `movabs rcx, imm64` (`48 B9 <imm64>`) sites in .text.
    std::unordered_map<uint64_t, uint32_t> sites;
    sites.reserve(8192);
    const uint8_t* code = img + text_va;
    for (uint32_t i = 0; i + 10u <= text_sz; ++i) {
        if (code[i] == 0x48u && code[i + 1u] == 0xB9u) {
            uint64_t hash = 0;
            std::memcpy(&hash, code + i + 2u, 8);
            if (hash == 0u)
                continue;
            const auto it = sites.find(hash);
            if (it == sites.end())
                sites.emplace(hash, text_va + i);
            else
                it->second = 0u;  // duplicate: reject
        }
    }

    for (const auto& [hash, site] : sites) {
        if (site == 0u)
            continue;
        if (g_host && g_host->natives.exists && g_host->natives.exists(hash))
            continue;
        const auto it = std::upper_bound(
            funcs.begin(), funcs.end(), site,
            [](uint32_t s, const FuncRange& f) { return s < f.begin; });
        if (it == funcs.begin())
            continue;
        const FuncRange f = *(it - 1);
        if (site >= f.end || f.begin < text_va || f.begin + 104u > ctx.image_size)
            continue;
        const uint8_t* head = img + f.begin;
        bool matched = false;
        for (uint32_t k = 24u; k < 96u; ++k) {
            if (head[k] != 0x83u || head[k + 1u] != 0x79u ||
                head[k + 2u] != 0x10u || head[k + 3u] != 0x00u) {
                continue;
            }
            uint32_t j = k + 4u;
            if (head[j] == 0x48u && head[j + 1u] == 0x89u && (head[j + 2u] & 0xF8u) == 0xC8u)
                j += 3u;
            uint32_t target = 0u;
            if (head[j] == 0x78u) {
                target = static_cast<uint32_t>(
                    static_cast<int64_t>(f.begin + j + 2u) + static_cast<int8_t>(head[j + 1u]));
            } else if (head[j] == 0x0Fu && head[j + 1u] == 0x88u) {
                int32_t rel = 0;
                std::memcpy(&rel, head + j + 2u, 4);
                target = static_cast<uint32_t>(static_cast<int64_t>(f.begin + j + 6u) + rel);
            } else {
                continue;
            }
            if (target <= site && (site - target) <= 12u) {
                matched = true;
                break;
            }
        }
        if (matched)
            ctx.found.emplace_back(hash, f.begin);
    }
}

void init_extended_prologue_natives(uint64_t base, uint32_t image_size) noexcept
{
    if (!g_native_registry || base == 0u || image_size == 0u)
        return;
    ExtendedNativeScanCtx scan{base, image_size, {}};
    const auto fault = vise::core::invoke_guarded(scan_extended_natives_thunk, &scan);
    if (fault.faulted) {
        log_msg(VISE_LOG_WARN, "extended-prologue native scan faulted");
        return;
    }
    uint32_t registered = 0u;
    for (const auto& [hash, rva] : scan.found) {
        const char* name = nullptr;
        void* handler_addr = reinterpret_cast<void*>(static_cast<uintptr_t>(base + rva));
        if (hash == 0x9F47B86CD5A28148ull) {
            name = "GRAPHICS::_DRAW_SCRIPT_SPRITE_WITH_UV";
            g_sprite_handler_ptr = handler_addr;
        }
        if (g_native_registry->register_native(hash, &invoke_direct_title_native, handler_addr,
                                               name ? std::string_view(name) : std::string_view{}) ==
            VISE_OK) {
            ++registered;
            try {
                g_direct_native_hashes.emplace(handler_addr, hash);
            } catch (...) {
            }
        }
    }
    if (registered > 0u) {
        log_msg(VISE_LOG_INFO,
                "registered " + std::to_string(registered) +
                    " extended-prologue title native(s) (including GRAPHICS::_DRAW_SCRIPT_SPRITE_WITH_UV)");
    }
}

// ---- Text labels (VISE::_SET_TEXT_LABEL / _CLEAR_TEXT_LABEL / _GET_TEXT_LABEL) ----

struct TextLabelLocateCtx {
    uint64_t base = 0u;
    uint32_t image_size = 0u;
    vise::core::LocatorResult result{};
};

void locate_text_labels_thunk(void* user)
{
    auto& ctx = *static_cast<TextLabelLocateCtx*>(user);
    const auto* img_bytes = reinterpret_cast<const std::byte*>(static_cast<uintptr_t>(ctx.base));
    const std::span<const std::byte> image_span(img_bytes, ctx.image_size);
    const std::size_t hdr_len = std::min<std::size_t>(ctx.image_size, 0x4000u);
    const auto code_ranges = vise::core::executable_code_ranges(image_span.first(hdr_len), ctx.image_size);
    if (code_ranges.empty())
        return;

    std::vector<vise::core::LocatorStep> steps;
    steps.reserve(7);
    {
        vise::core::LocatorStep s{};
        s.name = "exists";
        s.scan = "56 57 53 48 83 EC 30 48 8D 3D ?? ?? ?? ?? 89 CE 48 89 F9 E8 ?? ?? ?? ?? 48 B8 00 00 00 00 FF FF FF FF";
        steps.push_back(std::move(s));
    }
    {
        vise::core::LocatorStep s{};
        s.name = "text_lock";
        s.from = "exists";
        s.rel32 = 0x0Au;
        steps.push_back(std::move(s));
    }
    {
        vise::core::LocatorStep s{};
        s.name = "lock";
        s.from = "exists";
        s.rel32 = 0x14u;
        s.expect = "41 57 41 56 56 57 55 53 48 83 EC 28 8B 69 1C 48";
        steps.push_back(std::move(s));
    }
    {
        // PengVIn's own menu hooks words_of (CText::Get): locate_code checks expectations against
        // the title's own code (port/title_code.hpp), not the jump there now.
        vise::core::LocatorStep s{};
        s.name = "words_of";
        s.from = "exists";
        s.rel32 = 0x30u;
        s.expect = "56 57 53 48 83 EC 40 45 31 C9 31 F6 E8 ?? ?? ?? ??";
        steps.push_back(std::move(s));
    }
    {
        vise::core::LocatorStep s{};
        s.name = "unlock";
        s.from = "exists";
        s.rel32 = 0x3Eu;
        s.expect = "48 8B 01 FF 49 10 75 ?? 49 B8 00 00 00 00 FF FF";
        steps.push_back(std::move(s));
    }
    {
        // Another mod (extended-shops, for one) may have hooked find_entry: checked as words_of is.
        vise::core::LocatorStep s{};
        s.name = "find_entry";
        s.from = "words_of";
        s.rel32 = 0x0Du;
        s.expect = "41 57 41 56 41 55 41 54 56 57 55 53 48 83 EC 78 C5 F9 7F 74 24 60";
        steps.push_back(std::move(s));
    }
    {
        vise::core::LocatorStep s{};
        s.name = "get_words";
        s.scan = "48 8B 41 08 C5 F8 57 C0 49 89 40 18 C4 C1 78 11 00 66 41 C7 40 10 00 00 48 83 79 08 00 0F 95 C0 C3";
        steps.push_back(std::move(s));
    }

    const vise::core::LocatorImage img{image_span, code_ranges};
    ctx.result = vise::core::locate_code(steps, img);
}

bool init_text_labels(uint64_t base, uint32_t image_size) noexcept
{
    if (!g_native_registry || base == 0u || image_size == 0u)
        return false;

    TextLabelLocateCtx locate_ctx{base, image_size, {}};
    const auto fault = vise::core::invoke_guarded(locate_text_labels_thunk, &locate_ctx);
    if (fault.faulted || !locate_ctx.result.ok) {
        log_msg(VISE_LOG_WARN,
                std::string("VISE::_SET_TEXT_LABEL locator failed: ") +
                    (fault.faulted ? "faulted" : locate_ctx.result.error));
        return false;
    }

    vise::core::TextLabelsHook hook{};
    if (!vise::core::text_labels_from_located(locate_ctx.result, hook)) {
        log_msg(VISE_LOG_WARN, "VISE::_SET_TEXT_LABEL: missing located address");
        return false;
    }

    g_text_labels = std::make_unique<vise::core::TextLabelsNative>(
        g_core_config.text_label_max_overrides, g_core_config.text_label_store_kib);
    if (!vise::core::resolve_text_labels(hook, base, image_size, g_text_labels->game)) {
        g_text_labels.reset();
        log_msg(VISE_LOG_WARN, "VISE::_SET_TEXT_LABEL: resolve_text_labels failed");
        return false;
    }
    g_text_labels->thread_ready = &has_valid_title_thread;
    g_text_labels->on_fault = &log_text_labels_fault;
    g_text_labels->log = [](bool warn, const char* line) {
        log_msg(warn ? VISE_LOG_WARN : VISE_LOG_INFO, line ? line : "");
    };

    if (g_native_registry->register_native(
            vise::core::text_label_set_native_hash, &vise::core::text_label_set_native,
            g_text_labels.get(), vise::core::text_label_set_native_name) != VISE_OK) {
        g_text_labels.reset();
        return false;
    }
    if (g_native_registry->register_native(
            vise::core::text_label_clear_native_hash, &vise::core::text_label_clear_native,
            g_text_labels.get(), vise::core::text_label_clear_native_name) != VISE_OK) {
        (void)g_native_registry->unregister_native(vise::core::text_label_set_native_hash);
        g_text_labels.reset();
        return false;
    }
    (void)g_native_registry->register_native(
        vise::core::text_label_get_native_hash, &vise::core::text_label_get_native,
        g_text_labels.get(), vise::core::text_label_get_native_name);

    g_text_labels_ready = true;
    log_msg(VISE_LOG_INFO, "VISE::_SET_TEXT_LABEL, _CLEAR_TEXT_LABEL, _GET_TEXT_LABEL registered");
    return true;
}

// ---- Native Phone Apps Folder interceptor ----
// Keeps a single mod app directly on the phone's 16th slot; as soon as 2+ mod apps
// are registered (Luau scripts or native C/Rust mods such as PandaMart), replaces
// VISE's sideways multipage pager with one clean "Apps" folder tile on slot 16 and
// dispatches launches from scripts/vise_phone_folder.luau back to each app's app_poll.

namespace {

constexpr const char* kFolderAppName = "pengvin_phone_folder";
constexpr uint32_t kFolderVirtualId = 0x5F01DE00u;
constexpr uint32_t kFirstModVirtualId = 0x41000001u;
constexpr const char* kTopicFolderAsk = "pengvin_phone_folder:ask";
constexpr const char* kTopicFolderApps = "pengvin_phone_folder:apps";
constexpr const char* kTopicFolderOpen = "pengvin_phone_folder:open";

struct FolderAppEntry {
    uint32_t id = 0u;
    uint32_t real_tile_id = 0u;
    std::string name;
    std::string label;
    uint64_t icon_key = 0u;
    std::string picture_name;
    bool locked = false;
    bool dot = false;
    bool native_ui = false;
    uint32_t pending_launches = 0u;
};

struct PhoneFolderState {
    std::mutex mutex;
    std::vector<FolderAppEntry> apps;
    std::unordered_map<uint64_t, std::string> pictures;
    uint32_t next_virtual_id = kFirstModVirtualId;
    bool folder_registered = false;
    std::string folder_label = "Apps";
    uint64_t folder_icon_key = 0u;
    uint32_t folder_real_tile_id = 0u;
    bool sync_dirty = false;
    vise_handle_t sub_ask{};
    vise_handle_t sub_open{};
};

PhoneFolderState g_phone_folder;

std::string stem_from_path(const char* path) noexcept
{
    if (!path || !*path)
        return {};
    std::string_view sv(path);
    const std::size_t slash = sv.find_last_of("/\\");
    if (slash != std::string_view::npos)
        sv.remove_prefix(slash + 1u);
    const std::size_t dot = sv.find_last_of('.');
    if (dot != std::string_view::npos && dot > 0u)
        sv = sv.substr(0u, dot);
    return std::string(sv);
}

void append_json_escaped(std::string& out, std::string_view sv)
{
    out.push_back('"');
    for (unsigned char c : sv) {
        switch (c) {
            case '"':  out += "\\\""; break;
            case '\\': out += "\\\\"; break;
            case '\b': out += "\\b";  break;
            case '\f': out += "\\f";  break;
            case '\n': out += "\\n";  break;
            case '\r': out += "\\r";  break;
            case '\t': out += "\\t";  break;
            default:
                if (c < 0x20u) {
                    char buf[8];
                    std::snprintf(buf, sizeof(buf), "\\u%04x", static_cast<unsigned>(c));
                    out += buf;
                } else {
                    out.push_back(static_cast<char>(c));
                }
                break;
        }
    }
    out.push_back('"');
}

bool parse_json_u32_field(std::string_view json, std::string_view key, uint32_t& out_val) noexcept
{
    std::string needle;
    needle.reserve(key.size() + 2u);
    needle.push_back('"');
    needle.append(key);
    needle.push_back('"');
    std::size_t pos = json.find(needle);
    if (pos == std::string_view::npos)
        return false;
    pos = json.find(':', pos + needle.size());
    if (pos == std::string_view::npos)
        return false;
    ++pos;
    while (pos < json.size() && (json[pos] == ' ' || json[pos] == '\t' || json[pos] == '\r' || json[pos] == '\n'))
        ++pos;
    if (pos >= json.size() || json[pos] < '0' || json[pos] > '9')
        return false;
    uint64_t v = 0u;
    while (pos < json.size() && json[pos] >= '0' && json[pos] <= '9') {
        v = v * 10u + static_cast<uint64_t>(json[pos] - '0');
        if (v > 0xFFFFFFFFull)
            return false;
        ++pos;
    }
    out_val = static_cast<uint32_t>(v);
    return true;
}

void emit_folder_apps_event() noexcept
{
    if (!g_core)
        return;
    std::string json;
    {
        std::scoped_lock lock(g_phone_folder.mutex);
        const bool active = g_phone_folder.folder_registered && g_phone_folder.apps.size() >= 2u;
        json.reserve(128u + g_phone_folder.apps.size() * 128u);
        json += active ? "{\"active\":true,\"apps\":[" : "{\"active\":false,\"apps\":[";
        for (std::size_t i = 0u; i < g_phone_folder.apps.size(); ++i) {
            const auto& a = g_phone_folder.apps[i];
            if (i > 0u)
                json.push_back(',');
            char id_buf[32];
            char icon_buf[32];
            std::snprintf(id_buf, sizeof(id_buf), "%u", a.id);
            std::snprintf(icon_buf, sizeof(icon_buf), "0x%016llx",
                          static_cast<unsigned long long>(a.icon_key));
            json += "{\"id\":";
            json += id_buf;
            json += ",\"name\":";
            append_json_escaped(json, a.name);
            json += ",\"label\":";
            append_json_escaped(json, a.label);
            json += ",\"icon\":\"";
            json += icon_buf;
            json += "\",\"picture\":";
            append_json_escaped(json, a.picture_name);
            json += ",\"locked\":";
            json += (a.locked ? "true" : "false");
            json += ",\"native_ui\":";
            json += (a.native_ui ? "true}" : "false}");
        }
        json += "]}";
    }
    (void)g_core->emit_event(kTopicFolderApps, json, VISE_EVENT_EMIT_DEFERRED);
}

// Reconciles slot 16 between single-app direct mode and multi-app folder mode.
// Must be called on the title script thread with g_phone_folder.mutex NOT held.
void sync_folder_home_tile() noexcept
{
    const auto* real = g_real_game_ui_api;
    if (!real || !real->phone_app_add || !real->phone_app_remove || !has_valid_title_thread())
        return;

    // Collect actions under the lock, then execute real GameUI calls outside the lock.
    std::vector<uint32_t> to_remove;
    bool add_folder = false;
    std::string folder_label;
    uint64_t folder_icon = 0u;
    bool folder_any_dot = false;

    bool add_single = false;
    uint32_t single_id = 0u;
    std::string single_name;
    std::string single_label;
    uint64_t single_icon = 0u;
    bool single_locked = false;
    bool single_dot = false;
    uint32_t existing_folder_tile_id = 0u;

    {
        std::scoped_lock lock(g_phone_folder.mutex);
        const bool want_folder = g_phone_folder.folder_registered && g_phone_folder.apps.size() >= 2u;
        if (want_folder) {
            for (auto& app : g_phone_folder.apps) {
                if (app.dot)
                    folder_any_dot = true;
                if (app.real_tile_id != 0u) {
                    to_remove.push_back(app.real_tile_id);
                    app.real_tile_id = 0u;
                }
            }
            if (g_phone_folder.folder_real_tile_id == 0u && g_phone_folder.folder_icon_key != 0u) {
                add_folder = true;
                folder_label = g_phone_folder.folder_label;
                folder_icon = g_phone_folder.folder_icon_key;
            } else {
                existing_folder_tile_id = g_phone_folder.folder_real_tile_id;
            }
        } else {
            if (g_phone_folder.folder_real_tile_id != 0u) {
                to_remove.push_back(g_phone_folder.folder_real_tile_id);
                g_phone_folder.folder_real_tile_id = 0u;
            }
            if (g_phone_folder.apps.size() == 1u && g_phone_folder.apps[0].real_tile_id == 0u) {
                add_single = true;
                single_id = g_phone_folder.apps[0].id;
                single_name = g_phone_folder.apps[0].name;
                single_label = g_phone_folder.apps[0].label;
                single_icon = g_phone_folder.apps[0].icon_key;
                single_locked = g_phone_folder.apps[0].locked;
                single_dot = g_phone_folder.apps[0].dot;
            }
        }
        g_phone_folder.sync_dirty = false;
    }

    for (uint32_t id : to_remove) {
        (void)real->phone_app_remove(real->ctx, id);
    }

    if (add_folder) {
        uint32_t tile_id = 0u;
        const auto st = real->phone_app_add(real->ctx, kFolderAppName, folder_label.c_str(),
                                            folder_icon, &tile_id);
        if (tile_id != 0u && (st == VISE_OK || st == VISE_ERR_UNAVAILABLE)) {
            if (folder_any_dot && real->phone_app_dot) {
                (void)real->phone_app_dot(real->ctx, tile_id, 1);
            }
            bool keep = false;
            {
                std::scoped_lock lock(g_phone_folder.mutex);
                if (g_phone_folder.folder_registered && g_phone_folder.apps.size() >= 2u) {
                    g_phone_folder.folder_real_tile_id = tile_id;
                    keep = true;
                }
            }
            if (!keep) {
                (void)real->phone_app_remove(real->ctx, tile_id);
            }
        } else {
            std::scoped_lock lock(g_phone_folder.mutex);
            g_phone_folder.sync_dirty = true;
        }
    } else if (existing_folder_tile_id != 0u && real->phone_app_dot) {
        (void)real->phone_app_dot(real->ctx, existing_folder_tile_id, folder_any_dot ? 1 : 0);
    } else if (add_single) {
        uint32_t tile_id = 0u;
        const auto st = real->phone_app_add(real->ctx, single_name.c_str(), single_label.c_str(),
                                            single_icon, &tile_id);
        if (tile_id != 0u && (st == VISE_OK || st == VISE_ERR_UNAVAILABLE)) {
            if (single_locked && real->phone_app_lock) {
                (void)real->phone_app_lock(real->ctx, tile_id, 1);
            }
            if (single_dot && real->phone_app_dot) {
                (void)real->phone_app_dot(real->ctx, tile_id, 1);
            }
            bool keep = false;
            {
                std::scoped_lock lock(g_phone_folder.mutex);
                if (g_phone_folder.apps.size() == 1u && g_phone_folder.apps[0].id == single_id) {
                    g_phone_folder.apps[0].real_tile_id = tile_id;
                    keep = true;
                }
            }
            if (!keep) {
                (void)real->phone_app_remove(real->ctx, tile_id);
            }
        } else {
            std::scoped_lock lock(g_phone_folder.mutex);
            g_phone_folder.sync_dirty = true;
        }
    }
}

vise_status_t VISE_CALL folder_picture_load(void* ctx, const char* path, const char* name,
                                            uint64_t* out_key) noexcept
{
    const auto* real = g_real_game_ui_api;
    if (!real || !real->picture_load)
        return VISE_ERR_NOT_SUPPORTED;
    const auto st = real->picture_load(ctx, path, name, out_key);
    if (st == VISE_OK && out_key && *out_key != 0u) {
        std::string pic = (name && *name) ? std::string(name) : stem_from_path(path);
        if (!pic.empty()) {
            bool changed = false;
            {
                std::scoped_lock lock(g_phone_folder.mutex);
                g_phone_folder.pictures[*out_key] = pic;
                for (auto& app : g_phone_folder.apps) {
                    if (app.icon_key == *out_key && app.picture_name != pic) {
                        app.picture_name = pic;
                        changed = true;
                    }
                }
            }
            if (changed)
                emit_folder_apps_event();
        }
    }
    return st;
}

vise_status_t VISE_CALL folder_picture_rgba(void* ctx, const char* name, uint32_t width,
                                            uint32_t height, const uint8_t* pixels,
                                            std::size_t byte_len, uint64_t* out_key) noexcept
{
    const auto* real = g_real_game_ui_api;
    if (!real || !real->picture_rgba)
        return VISE_ERR_NOT_SUPPORTED;
    const auto st = real->picture_rgba(ctx, name, width, height, pixels, byte_len, out_key);
    if (st == VISE_OK && out_key && *out_key != 0u && name && *name) {
        std::string pic(name);
        bool changed = false;
        {
            std::scoped_lock lock(g_phone_folder.mutex);
            g_phone_folder.pictures[*out_key] = pic;
            for (auto& app : g_phone_folder.apps) {
                if (app.icon_key == *out_key && app.picture_name != pic) {
                    app.picture_name = pic;
                    changed = true;
                }
            }
        }
        if (changed)
            emit_folder_apps_event();
    }
    return st;
}

vise_status_t VISE_CALL folder_picture_release(void* ctx, uint64_t key) noexcept
{
    const auto* real = g_real_game_ui_api;
    if (!real || !real->picture_release)
        return VISE_ERR_NOT_SUPPORTED;
    const auto st = real->picture_release(ctx, key);
    if (st == VISE_OK) {
        std::scoped_lock lock(g_phone_folder.mutex);
        g_phone_folder.pictures.erase(key);
    }
    return st;
}

vise_status_t folder_phone_app_add_impl(void* ctx, const char* name, const char* label,
                                        uint64_t icon_key, uint32_t* out_id,
                                        bool native_ui) noexcept
{
    if (!out_id)
        return VISE_ERR_INVALID_ARG;
    *out_id = 0u;
    const auto* real = g_real_game_ui_api;
    if (!real || !real->phone_app_add)
        return VISE_ERR_NOT_SUPPORTED;
    if (!name || !*name || icon_key == 0u)
        return VISE_ERR_INVALID_ARG;

    const std::string name_str(name);
    const std::string label_str = (label && *label) ? std::string(label) : name_str;

    // The built-in folder script registers itself under kFolderAppName.
    if (name_str == kFolderAppName) {
        {
            std::scoped_lock lock(g_phone_folder.mutex);
            g_phone_folder.folder_registered = true;
            g_phone_folder.folder_label = label_str;
            g_phone_folder.folder_icon_key = icon_key;
            g_phone_folder.sync_dirty = true;
        }
        sync_folder_home_tile();
        emit_folder_apps_event();
        *out_id = kFolderVirtualId;
        return VISE_OK;
    }

    // Update existing registration with the same name in place.
    uint32_t existing_id = 0u;
    uint32_t existing_real_tile = 0u;
    std::size_t current_count = 0u;
    {
        std::scoped_lock lock(g_phone_folder.mutex);
        current_count = g_phone_folder.apps.size();
        for (auto& app : g_phone_folder.apps) {
            if (app.name == name_str) {
                app.label = label_str;
                app.icon_key = icon_key;
                app.native_ui = app.native_ui || native_ui;
                if (auto it = g_phone_folder.pictures.find(icon_key); it != g_phone_folder.pictures.end())
                    app.picture_name = it->second;
                existing_id = app.id;
                existing_real_tile = app.real_tile_id;
                break;
            }
        }
    }
    if (existing_id != 0u) {
        if (existing_real_tile != 0u) {
            uint32_t dummy = 0u;
            (void)real->phone_app_add(ctx, name_str.c_str(), label_str.c_str(), icon_key, &dummy);
        }
        emit_folder_apps_event();
        *out_id = existing_id;
        return VISE_OK;
    }

    // First mod app: place directly on slot 16 so single-app setups (including PandaMart)
    // get their own native home tile with zero extra taps.
    if (current_count == 0u) {
        uint32_t real_id = 0u;
        const auto st = real->phone_app_add(ctx, name_str.c_str(), label_str.c_str(), icon_key, &real_id);
        if (real_id == 0u || (st != VISE_OK && st != VISE_ERR_UNAVAILABLE))
            return st;
        {
            std::scoped_lock lock(g_phone_folder.mutex);
            FolderAppEntry entry;
            entry.id = real_id;
            entry.real_tile_id = real_id;
            entry.name = name_str;
            entry.label = label_str;
            entry.icon_key = icon_key;
            entry.native_ui = native_ui;
            if (auto it = g_phone_folder.pictures.find(icon_key); it != g_phone_folder.pictures.end())
                entry.picture_name = it->second;
            g_phone_folder.apps.push_back(std::move(entry));
            g_phone_folder.sync_dirty = (g_phone_folder.apps.size() >= 2u);
        }
        sync_folder_home_tile();
        emit_folder_apps_event();
        *out_id = real_id;
        return st;
    }

    // Second or subsequent mod app: allocate a stable virtual id and switch slot 16 to the Apps folder.
    if (!g_game_ui || !g_game_ui->phone_ready.load(std::memory_order_acquire))
        return VISE_ERR_UNAVAILABLE;

    uint32_t assigned_id = 0u;
    {
        std::scoped_lock lock(g_phone_folder.mutex);
        assigned_id = g_phone_folder.next_virtual_id++;
        while (assigned_id == 0u || assigned_id == kFolderVirtualId)
            assigned_id = g_phone_folder.next_virtual_id++;
        FolderAppEntry entry;
        entry.id = assigned_id;
        entry.real_tile_id = 0u;
        entry.name = name_str;
        entry.label = label_str;
        entry.icon_key = icon_key;
        entry.native_ui = native_ui;
        if (auto it = g_phone_folder.pictures.find(icon_key); it != g_phone_folder.pictures.end())
            entry.picture_name = it->second;
        g_phone_folder.apps.push_back(std::move(entry));
        g_phone_folder.sync_dirty = true;
    }
    sync_folder_home_tile();
    emit_folder_apps_event();
    *out_id = assigned_id;
    return VISE_OK;
}

vise_status_t VISE_CALL folder_phone_app_add(void* ctx, const char* name, const char* label,
                                             uint64_t icon_key, uint32_t* out_id) noexcept
{
    return folder_phone_app_add_impl(ctx, name, label, icon_key, out_id, false);
}

vise_status_t VISE_CALL folder_phone_app_add_native(void* ctx, const char* name, const char* label,
                                                    uint64_t icon_key, uint32_t* out_id) noexcept
{
    return folder_phone_app_add_impl(ctx, name, label, icon_key, out_id, true);
}

vise_status_t VISE_CALL folder_phone_app_remove(void* ctx, uint32_t id) noexcept
{
    const auto* real = g_real_game_ui_api;
    if (!real || !real->phone_app_remove)
        return VISE_ERR_NOT_SUPPORTED;
    if (id == 0u)
        return VISE_ERR_INVALID_ARG;

    if (id == kFolderVirtualId) {
        uint32_t tile_id = 0u;
        {
            std::scoped_lock lock(g_phone_folder.mutex);
            g_phone_folder.folder_registered = false;
            tile_id = g_phone_folder.folder_real_tile_id;
            g_phone_folder.folder_real_tile_id = 0u;
            g_phone_folder.sync_dirty = true;
        }
        if (tile_id != 0u)
            (void)real->phone_app_remove(ctx, tile_id);
        sync_folder_home_tile();
        return VISE_OK;
    }

    uint32_t real_tile_id = 0u;
    bool found = false;
    {
        std::scoped_lock lock(g_phone_folder.mutex);
        for (auto it = g_phone_folder.apps.begin(); it != g_phone_folder.apps.end(); ++it) {
            if (it->id == id) {
                real_tile_id = it->real_tile_id;
                g_phone_folder.apps.erase(it);
                g_phone_folder.sync_dirty = true;
                found = true;
                break;
            }
        }
    }
    if (!found)
        return real->phone_app_remove(ctx, id);

    if (real_tile_id != 0u)
        (void)real->phone_app_remove(ctx, real_tile_id);
    sync_folder_home_tile();
    emit_folder_apps_event();
    return VISE_OK;
}

vise_status_t VISE_CALL folder_phone_app_poll(void* ctx, uint32_t id, uint32_t* out_opened) noexcept
{
    if (!out_opened)
        return VISE_ERR_INVALID_ARG;
    *out_opened = 0u;
    const auto* real = g_real_game_ui_api;
    if (!real || !real->phone_app_poll)
        return VISE_ERR_NOT_SUPPORTED;
    if (id == 0u)
        return VISE_ERR_INVALID_ARG;

    if (id == kFolderVirtualId) {
        uint32_t tile_id = 0u;
        bool need_sync = false;
        {
            std::scoped_lock lock(g_phone_folder.mutex);
            need_sync = g_phone_folder.sync_dirty ||
                        (g_phone_folder.folder_registered && g_phone_folder.apps.size() >= 2u &&
                         g_phone_folder.folder_real_tile_id == 0u);
            tile_id = g_phone_folder.folder_real_tile_id;
        }
        if (need_sync) {
            sync_folder_home_tile();
            std::scoped_lock lock(g_phone_folder.mutex);
            tile_id = g_phone_folder.folder_real_tile_id;
        }
        if (tile_id == 0u)
            return VISE_OK;
        uint32_t opened = 0u;
        const auto st = real->phone_app_poll(ctx, tile_id, &opened);
        if (st == VISE_OK && opened == tile_id)
            *out_opened = kFolderVirtualId;
        return st;
    }

    uint32_t real_tile_id = 0u;
    bool found = false;
    {
        std::scoped_lock lock(g_phone_folder.mutex);
        for (auto& app : g_phone_folder.apps) {
            if (app.id == id) {
                found = true;
                if (app.pending_launches > 0u) {
                    --app.pending_launches;
                    *out_opened = id;
                    return VISE_OK;
                }
                real_tile_id = app.real_tile_id;
                break;
            }
        }
    }
    if (!found)
        return real->phone_app_poll(ctx, id, out_opened);
    if (real_tile_id == 0u)
        return VISE_OK;

    uint32_t opened = 0u;
    const auto st = real->phone_app_poll(ctx, real_tile_id, &opened);
    if (st == VISE_OK && opened == real_tile_id)
        *out_opened = id;
    return st;
}

vise_status_t VISE_CALL folder_phone_app_lock(void* ctx, uint32_t id, int32_t locked) noexcept
{
    const auto* real = g_real_game_ui_api;
    if (!real || !real->phone_app_lock)
        return VISE_ERR_NOT_SUPPORTED;
    if (id == 0u)
        return VISE_ERR_INVALID_ARG;

    if (id == kFolderVirtualId) {
        uint32_t tile_id = 0u;
        {
            std::scoped_lock lock(g_phone_folder.mutex);
            tile_id = g_phone_folder.folder_real_tile_id;
        }
        return tile_id != 0u ? real->phone_app_lock(ctx, tile_id, locked) : VISE_OK;
    }

    uint32_t real_tile_id = 0u;
    bool found = false;
    {
        std::scoped_lock lock(g_phone_folder.mutex);
        for (auto& app : g_phone_folder.apps) {
            if (app.id == id) {
                app.locked = (locked != 0);
                real_tile_id = app.real_tile_id;
                found = true;
                break;
            }
        }
    }
    if (!found)
        return real->phone_app_lock(ctx, id, locked);

    emit_folder_apps_event();
    return real_tile_id != 0u ? real->phone_app_lock(ctx, real_tile_id, locked) : VISE_OK;
}

vise_status_t VISE_CALL folder_phone_app_dot(void* ctx, uint32_t id, int32_t active) noexcept
{
    const auto* real = g_real_game_ui_api;
    if (!real || !real->phone_app_dot)
        return VISE_ERR_NOT_SUPPORTED;
    if (id == 0u || (active != 0 && active != 1))
        return VISE_ERR_INVALID_ARG;

    if (id == kFolderVirtualId) {
        uint32_t tile_id = 0u;
        {
            std::scoped_lock lock(g_phone_folder.mutex);
            tile_id = g_phone_folder.folder_real_tile_id;
        }
        return tile_id != 0u ? real->phone_app_dot(ctx, tile_id, active) : VISE_OK;
    }

    uint32_t real_tile_id = 0u;
    uint32_t folder_tile_id = 0u;
    bool any_dot = false;
    bool found = false;
    {
        std::scoped_lock lock(g_phone_folder.mutex);
        for (auto& app : g_phone_folder.apps) {
            if (app.id == id) {
                app.dot = (active != 0);
                real_tile_id = app.real_tile_id;
                found = true;
            }
            if (app.dot)
                any_dot = true;
        }
        folder_tile_id = g_phone_folder.folder_real_tile_id;
    }
    if (!found)
        return real->phone_app_dot(ctx, id, active);
    if (real_tile_id != 0u)
        return real->phone_app_dot(ctx, real_tile_id, active);
    if (folder_tile_id != 0u)
        return real->phone_app_dot(ctx, folder_tile_id, any_dot ? 1 : 0);
    return VISE_OK;
}

void VISE_CALL on_folder_ask_event(void*, vise_str_view_t, vise_str_view_t) noexcept
{
    emit_folder_apps_event();
}

void VISE_CALL on_folder_open_event(void*, vise_str_view_t, vise_str_view_t payload_sv) noexcept
{
    if (!payload_sv.data || payload_sv.len == 0u)
        return;
    const std::string_view payload(payload_sv.data, payload_sv.len);
    uint32_t app_id = 0u;
    if (!parse_json_u32_field(payload, "id", app_id) || app_id == 0u)
        return;
    std::scoped_lock lock(g_phone_folder.mutex);
    for (auto& app : g_phone_folder.apps) {
        if (app.id == app_id) {
            ++app.pending_launches;
            break;
        }
    }
}

vise_status_t VISE_CALL phone_folder_plugin_init(const vise_host_api_v1* host,
                                                 vise_plugin_info_v1* info) noexcept
{
    if (!host || !info)
        return VISE_ERR_INVALID_ARG;
    info->size = static_cast<uint32_t>(sizeof(vise_plugin_info_v1));
    info->abi_major = VISE_ABI_MAJOR;
    info->abi_minor = VISE_ABI_MINOR;
    info->name = vise_str_view_t{"pengvin_phone_folder", 20u};
    info->version = vise_str_view_t{"1.0.0", 5u};
    info->author = vise_str_view_t{"PengVIn", 7u};
    if (host->subscribe_event) {
        (void)host->subscribe_event(
            host->ctx, vise_str_view_t{kTopicFolderAsk, std::strlen(kTopicFolderAsk)},
            &on_folder_ask_event, nullptr, &g_phone_folder.sub_ask);
        (void)host->subscribe_event(
            host->ctx, vise_str_view_t{kTopicFolderOpen, std::strlen(kTopicFolderOpen)},
            &on_folder_open_event, nullptr, &g_phone_folder.sub_open);
    }
    return VISE_OK;
}

void VISE_CALL phone_folder_plugin_shutdown(const vise_host_api_v1* host) noexcept
{
    if (host && host->unsubscribe_event) {
        if (g_phone_folder.sub_ask.id != 0u)
            (void)host->unsubscribe_event(host->ctx, g_phone_folder.sub_ask);
        if (g_phone_folder.sub_open.id != 0u)
            (void)host->unsubscribe_event(host->ctx, g_phone_folder.sub_open);
    }
    std::scoped_lock lock(g_phone_folder.mutex);
    g_phone_folder.sub_ask = {};
    g_phone_folder.sub_open = {};
    g_phone_folder.apps.clear();
    g_phone_folder.pictures.clear();
    g_phone_folder.folder_registered = false;
    g_phone_folder.folder_real_tile_id = 0u;
    g_phone_folder.folder_icon_key = 0u;
    g_phone_folder.sync_dirty = false;
}

}  // namespace

// ---- Detour installation helpers for GameUiRuntime ----

bool install_site_detour(uint64_t base, uint32_t rva, const uint8_t* expected, size_t expected_len,
                         void* detour, void** out_trampoline) noexcept;

vise_port::CallSiteError install_call_site_hook(uint64_t base, uint32_t rva,
                                                const std::array<uint8_t, 5>& expected, void* detour,
                                                std::atomic<void*>& out_original) noexcept;

void remove_site_detour(void* site) noexcept;

// In core_platform.cpp.
extern "C" bool pengvin_vise_install_detour(void* site, const uint8_t* expected, size_t expected_len,
                                            void* detour, void** out_trampoline) noexcept;
extern "C" bool pengvin_vise_remove_detour(void* site) noexcept;
#ifdef _WIN32
extern "C" bool pengvin_vise_windows_shape(void* site, const uint8_t (&original)[16]) noexcept;
#endif
extern "C" const char* pengvin_vise_last_detour_refusal() noexcept;

// Why this thread's last install_site_detour was refused. A host with detour chains says why; the older
// install_detour reports only success or failure, so there this looks at the site afterwards and names
// the probable cause. That is a diagnosis, not the host's reason: the state may have changed in between.
std::string describe_detour_failure(uint64_t base, uint32_t rva, const uint8_t* expected,
                                    size_t expected_len) noexcept
{
    try {
        if (const char* reason = pengvin_vise_last_detour_refusal())
            return reason;
        if (!g_host || !g_host->hooks.install_detour)
            return "host detour API unavailable";
        const uintptr_t addr = static_cast<uintptr_t>(base + rva);
        const bool hooked_by_other =
            g_host->hooks.trampoline_for && g_host->hooks.trampoline_for(addr) != 0u;
        if (expected && expected_len > 0u && g_host->memory.read) {
            std::vector<uint8_t> live(expected_len);
            if (!g_host->memory.read(addr, live.data(), live.size()))
                return "probable cause: target address unreadable";
            if (std::memcmp(live.data(), expected, expected_len) != 0)
                return hooked_by_other ? "probable cause: already hooked by another mod"
                                       : "probable cause: prologue bytes differ from this build's";
        }
        if (hooked_by_other)
            return "probable cause: already hooked by another mod";
        return "host install_detour refused (no cause found at the site)";
    } catch (...) {
        return "host install_detour refused";
    }
}

void* VISE_GAME_CALL vise_text_lookup(void*, uint32_t, uint8_t, void*) noexcept;
bool store_overlay_game_atlas(const uint8_t* rgba, uint32_t width, uint32_t height) noexcept;

void remove_page_hooks_since(size_t start) noexcept
{
    for (size_t i = g_page_hooks.size(); i > start; --i) {
        const auto [site, original] = g_page_hooks[i - 1];
        if (pengvin_vise_remove_detour(site)) {
            original->store(nullptr, std::memory_order_release);
            g_page_hooks.erase(g_page_hooks.begin() + (i - 1));
        } else {
            log_msg(VISE_LOG_WARN, "game ui: page hook removal failed");
        }
    }
}

std::filesystem::path companion_scripts_dir();

void init_game_ui_runtime(uint64_t base, uint32_t image_size, const char* scripts_dir) noexcept
{
    g_pause_hook_failure_reason.clear();
    if (base == 0u || image_size == 0u) {
        g_pause_hook_failure_reason = "no matched target image";
        log_msg(VISE_LOG_WARN, "game ui: not set up: " + g_pause_hook_failure_reason);
        return;
    }

    vise::core::sprite_budget_set_log([](uint32_t current, int over) noexcept {
        char line[96];
        std::snprintf(line, sizeof(line), "game ui: script sprites %u/400 (%s)", current,
                      over ? "cap reached" : "approaching cap");
        log_game_ui_message(nullptr, line);
    });
    g_game_ui = std::make_unique<vise::core::GameUiRuntime>();
    g_game_ui->overlay_game_atlas_store = &store_overlay_game_atlas;
    g_game_ui->glyph_rasterizer_override = vise::port::unicode_glyph_rasterizer();
    const auto at = [base](uint32_t rva) {
        return reinterpret_cast<void*>(static_cast<uintptr_t>(base + rva));
    };

    // 1. Archive factory hooks (for game_atlas: gfxfontlib_efigs.gfx + input_icons.gfx).
    if (vise::core::game_ui_archive_watch_start(*g_game_ui, base, image_size)) {
        constexpr std::array<uint8_t, 16> create_prologue = {
            0x41, 0x56, 0x56, 0x57, 0x55, 0x53, 0x48, 0x83,
            0xEC, 0x30, 0x48, 0x89, 0xD6, 0x48, 0x89, 0xCB,
        };
        constexpr std::array<uint8_t, 15> create_plain_prologue = {
            0x41, 0x56, 0x56, 0x57, 0x53, 0x48, 0x83, 0xEC,
            0x28, 0x48, 0x89, 0xD6, 0x48, 0x89, 0xCF,
        };
        void* create_tramp = nullptr;
        void* plain_tramp = nullptr;
        const bool c_ok = install_site_detour(
            base, 0x00FC2490u, create_prologue.data(), create_prologue.size(),
            reinterpret_cast<void*>(&vise::core::game_ui_archive_create), &create_tramp);
        if (c_ok) {
            vise::core::game_ui_archive_original(false)->store(create_tramp, std::memory_order_release);
            g_game_ui_hooks.push_back(at(0x00FC2490u));
        }
        const bool p_ok = install_site_detour(
            base, 0x011A8970u, create_plain_prologue.data(), create_plain_prologue.size(),
            reinterpret_cast<void*>(&vise::core::game_ui_archive_create_plain), &plain_tramp);
        if (p_ok) {
            vise::core::game_ui_archive_original(true)->store(plain_tramp, std::memory_order_release);
            g_game_ui_hooks.push_back(at(0x011A8970u));
        }
        log_msg(VISE_LOG_INFO,
                std::string("game ui: archive factory hooks open=") + (c_ok ? "ok" : "skip") +
                    " plain=" + (p_ok ? "ok" : "skip"));
    }

    // 2. Initialize GameUiRuntime symbol tables for build 1.0.2.1.
    uint32_t hud_verified = 0u;
    uint32_t hud_missing = 0u;
    const std::string_view scripts_sv(scripts_dir ? scripts_dir : "");
    const std::u8string packages_u8 = scripts_sv.empty()
        ? std::u8string() : vise::mod_package::packages_root_for_scripts({}, scripts_sv).u8string();
    const std::string_view packages_sv(reinterpret_cast<const char*>(packages_u8.data()),
                                       packages_u8.size());
    (void)vise::core::init_game_ui(
        *g_game_ui, base, image_size, "1.0.2.1", scripts_sv, packages_sv, g_native_registry.get(),
        &has_valid_title_thread, &has_valid_title_script, &log_game_ui_message, nullptr,
        hud_verified, hud_missing, g_core_config.min_log_level,
        g_host ? g_host->title_timestamp : 0u);
    const std::u8string companion_u8 = companion_scripts_dir().u8string();
    g_game_ui->companion_scripts_dir.assign(companion_u8.begin(), companion_u8.end());

    // 3. Text lookup + Alert button hooks (needed by phone labels, pages, contacts).
    bool text_hook_ok = false;
    bool button_hook_ok = false;
    {
        constexpr std::array<uint8_t, 16> text_prologue = {
            0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54,
            0x56, 0x57, 0x55, 0x53, 0x48, 0x83, 0xEC, 0x78,
        };
        constexpr std::array<uint8_t, 16> button_prologue = {
            0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54,
            0x56, 0x57, 0x55, 0x53, 0x48, 0x83, 0xEC, 0x38,
        };
        void* text_tramp = nullptr;
        if (!g_core_config.game_ui_text) {
            log_msg(VISE_LOG_INFO, "game ui: text lookup hook skipped by vise.ini (game_ui_text = false)");
        } else if (install_site_detour(base, 0x37580D0u, text_prologue.data(), text_prologue.size(),
                                reinterpret_cast<void*>(&vise_text_lookup),
                                &text_tramp)) {
            vise::core::game_ui_text_hook_install(text_tramp);
            g_text_lookup_trampoline.store(text_tramp, std::memory_order_release);
            g_game_ui_hooks.push_back(at(0x37580D0u));
            text_hook_ok = true;
            log_msg(VISE_LOG_INFO, "game ui: text lookup hook installed");
        } else {
            log_msg(VISE_LOG_WARN, "game ui: text lookup hook not installed");
        }
        if (g_game_ui->page_symbols_ok) {
            void* button_tramp = nullptr;
            // PengVIn's menu links onto this function's detour chain too; the chain checks the
            // expected bytes against the function's own, and VISE's link runs in front of PengVIn's.
            if (install_site_detour(base, 0x2358620u, button_prologue.data(), button_prologue.size(),
                                    reinterpret_cast<void*>(&vise::core::game_ui_button_event),
                                    &button_tramp)) {
                vise::core::game_ui_button_hook_install(button_tramp);
                g_game_ui_hooks.push_back(at(0x2358620u));
                button_hook_ok = true;
                log_msg(VISE_LOG_INFO, "game ui: alert button hook installed");
            } else {
                log_msg(VISE_LOG_WARN, "game ui: alert button hook not installed");
            }
        }
    }
    vise::core::game_ui_set_text_ready(*g_game_ui, text_hook_ok);
    vise::core::game_ui_set_pages_ready(*g_game_ui, text_hook_ok && button_hook_ok);

    if (text_hook_ok && button_hook_ok && g_game_ui->page_tick_symbol_ok) {
        constexpr uint8_t tick[] = {0x41, 0x57, 0x41, 0x56, 0x41, 0x54, 0x56, 0x57,
                                    0x55, 0x53, 0x48, 0x81, 0xEC, 0xE0, 0, 0, 0};
        auto& original = vise::core::game_ui_alert_tick_original();
        if (install_site_detour(base, 0xCAC2C0u, tick, sizeof(tick),
                                reinterpret_cast<void*>(&vise::core::game_ui_alert_tick),
                                reinterpret_cast<void**>(&original))) {
            g_page_hooks.emplace_back(at(0xCAC2C0u), &original);
        } else {
            log_msg(VISE_LOG_WARN, "game ui: alert tick hook not installed");
        }
    }

    // 4. Picture asset override + image gates (needed by custom phone icons & wallpapers).
    bool override_ok = false;
    if (g_game_ui->picture_ready.load(std::memory_order_acquire) &&
        g_game_ui->picture_override_symbols_ok) {
        constexpr std::array<uint8_t, 15> asset_prologue = {
            0x41, 0x56, 0x56, 0x57, 0x53, 0x48, 0x83, 0xEC,
            0x58, 0x48, 0x89, 0xCF, 0x4C, 0x89, 0xC1,
        };
        constexpr std::array<uint8_t, 19> ready_prologue = {
            0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54, 0x56, 0x57,
            0x53, 0x48, 0x83, 0xEC, 0x30, 0x4C, 0x8B, 0x79, 0x08,
        };
        constexpr std::array<uint8_t, 15> size_prologue = {
            0x56, 0x48, 0x83, 0xEC, 0x20, 0x48, 0xC7,
            0x01, 0x00, 0x00, 0x00, 0x00, 0x48, 0x85, 0xD2,
        };
        auto& tr = vise::core::game_ui_picture_trampolines();
        void* asset_tramp = nullptr;
        void* ready_tramp = nullptr;
        void* size_tramp = nullptr;
        const bool asset_ok = install_site_detour(
            base, 0x4037A10u, asset_prologue.data(), asset_prologue.size(),
            reinterpret_cast<void*>(&vise::core::game_ui_asset_override), &asset_tramp);
        if (asset_ok) tr.asset.store(asset_tramp, std::memory_order_release);
        const bool ready_ok = asset_ok && install_site_detour(
            base, 0x13B8A20u, ready_prologue.data(), ready_prologue.size(),
            reinterpret_cast<void*>(&vise::core::game_ui_picture_ready), &ready_tramp);
        if (ready_ok) tr.ready.store(ready_tramp, std::memory_order_release);
        override_ok = ready_ok && install_site_detour(
            base, 0x15BE960u, size_prologue.data(), size_prologue.size(),
            reinterpret_cast<void*>(&vise::core::game_ui_picture_size), &size_tramp);
        if (override_ok) {
            tr.size.store(size_tramp, std::memory_order_release);
            g_game_ui_hooks.push_back(at(0x4037A10u));
            g_game_ui_hooks.push_back(at(0x13B8A20u));
            g_game_ui_hooks.push_back(at(0x15BE960u));
            log_msg(VISE_LOG_INFO, "game ui: picture asset override and image gates installed");
        } else {
            if (ready_ok) remove_site_detour(at(0x13B8A20u));
            if (asset_ok) remove_site_detour(at(0x4037A10u));
            log_msg(VISE_LOG_WARN, "game ui: picture asset override not installed");
        }
    }
    vise::core::game_ui_set_override_ready(*g_game_ui, override_ok);

    // 5. Phone home & grid hooks (register, unregister, field, cleared, text).
    bool phone_ok = false;
    if (!g_core_config.game_ui_phone)
        log_msg(VISE_LOG_INFO, "game ui: phone hooks skipped by vise.ini (game_ui_phone = false)");
    if (g_core_config.game_ui_phone && g_game_ui->phone_symbols_ok) {
        constexpr std::array<uint8_t, 18> register_prologue = {
            0x56, 0x48, 0x83, 0xEC, 0x30, 0x83, 0x79, 0x10, 0x00, 0x48,
            0x89, 0xCE, 0x0F, 0x88, 0x89, 0x00, 0x00, 0x00,
        };
        constexpr std::array<uint8_t, 14> unregister_prologue = {
            0x56, 0x48, 0x83, 0xEC, 0x30, 0x83, 0x79, 0x10,
            0x00, 0x48, 0x89, 0xCE, 0x78, 0x7F,
        };
        constexpr std::array<uint8_t, 13> field_stage_prologue = {
            0x56, 0x57, 0x48, 0x83, 0xEC, 0x28, 0x83, 0x79,
            0x10, 0x00, 0x48, 0x89, 0xCE,
        };
        constexpr std::array<uint8_t, 15> field_prologue = {
            0x56, 0x57, 0x48, 0x83, 0xEC, 0x28, 0x83, 0x79,
            0x10, 0x00, 0x48, 0x89, 0xCE, 0x78, 0x28,
        };
        constexpr std::array<uint8_t, 15> cleared_prologue = {
            0x56, 0x57, 0x48, 0x83, 0xEC, 0x28, 0x83, 0x79,
            0x10, 0x00, 0x48, 0x89, 0xCE, 0x78, 0x28,
        };
        constexpr std::array<uint8_t, 16> phone_text_prologue = {
            0x56, 0x57, 0x53, 0x48, 0x83, 0xEC, 0x30, 0x83,
            0x79, 0x10, 0x00, 0x48, 0x89, 0xCE, 0x78, 0x44,
        };
        void* reg_tramp = nullptr;
        void* unreg_tramp = nullptr;
        void* field_tramp = nullptr;
        void* cleared_tramp = nullptr;
        void* text_tramp = nullptr;
        bool field_detoured = false;
        const bool reg_ok = install_site_detour(
            base, 0x44CCEE0u, register_prologue.data(), register_prologue.size(),
            reinterpret_cast<void*>(&vise::core::game_ui_phone_register_object), &reg_tramp);
        const bool unreg_ok = reg_ok && install_site_detour(
            base, 0x44CE460u, unregister_prologue.data(), unregister_prologue.size(),
            reinterpret_cast<void*>(&vise::core::game_ui_phone_unregister_object), &unreg_tramp);
        bool field_ok = false;
        if (unreg_ok) {
            // Share 0x44CC9A0 (_EVENTS_UI_NOTIFY_FIELD_CHANGED) via chainable stage_entry
            // with mods like wasted-extender that also observe this exact 13-byte prologue.
            if (g_host && g_host->hooks.stage_entry &&
                g_host->hooks.stage_entry(
                    g_host->hooks.ctx, static_cast<uintptr_t>(base + 0x44CC9A0u),
                    field_stage_prologue.data(), field_stage_prologue.size(),
                    &phone_field_before, &phone_field_after, 0u,
                    reinterpret_cast<const uint64_t*>(&g_phone_field_gate))) {
                g_phone_field_gate.store(1u, std::memory_order_release);
                field_tramp = reinterpret_cast<void*>(&phone_field_noop);
                field_ok = true;
            } else {
                field_ok = install_site_detour(
                    base, 0x44CC9A0u, field_prologue.data(), field_prologue.size(),
                    reinterpret_cast<void*>(&vise::core::game_ui_phone_field_changed), &field_tramp);
                field_detoured = field_ok;
            }
        }
        const bool cleared_ok = field_ok && install_site_detour(
            base, 0x44CC860u, cleared_prologue.data(), cleared_prologue.size(),
            reinterpret_cast<void*>(&vise::core::game_ui_phone_array_cleared), &cleared_tramp);
        const bool text_ok = cleared_ok && install_site_detour(
            base, 0x37589B0u, phone_text_prologue.data(), phone_text_prologue.size(),
            reinterpret_cast<void*>(&vise::core::game_ui_phone_text_created), &text_tramp);
        if (reg_ok && unreg_ok && field_ok && cleared_ok && text_ok) {
            vise::core::game_ui_phone_hook_install(reg_tramp, unreg_tramp, field_tramp,
                                                   cleared_tramp, text_tramp);
            g_game_ui_hooks.push_back(at(0x44CCEE0u));
            g_game_ui_hooks.push_back(at(0x44CE460u));
            if (field_detoured)
                g_game_ui_hooks.push_back(at(0x44CC9A0u));
            g_game_ui_hooks.push_back(at(0x44CC860u));
            g_game_ui_hooks.push_back(at(0x37589B0u));
            phone_ok = true;
            log_msg(VISE_LOG_INFO, "game ui: phone home and grid hooks installed");
        } else {
            g_phone_field_gate.store(0u, std::memory_order_release);
            if (cleared_ok) remove_site_detour(at(0x44CC860u));
            if (field_detoured) remove_site_detour(at(0x44CC9A0u));
            if (unreg_ok) remove_site_detour(at(0x44CE460u));
            if (reg_ok) remove_site_detour(at(0x44CCEE0u));
            log_msg(VISE_LOG_WARN,
                    "game ui: phone hooks not installed: reg=" + std::to_string(reg_ok ? 1 : 0) +
                        " unreg=" + std::to_string(unreg_ok ? 1 : 0) +
                        " field=" + std::to_string(field_ok ? 1 : 0) +
                        " cleared=" + std::to_string(cleared_ok ? 1 : 0) +
                        " text=" + std::to_string(text_ok ? 1 : 0));
        }
    }
    vise::core::game_ui_set_phone_ready(*g_game_ui, phone_ok);

    // 6. Phone peek message hook (for phone app clicks/launches, focus, contacts).
    bool peek_hook_ok = false;
    if (phone_ok &&
        (g_game_ui->phone_contact_symbols_ok || g_game_ui->phone_event_symbols_ok)) {
        constexpr std::array<uint8_t, 15> peek_prologue = {
            0x56, 0x57, 0x48, 0x83, 0xEC, 0x28, 0x83, 0x79,
            0x10, 0x00, 0x48, 0x89, 0xCE, 0x78, 0x35,
        };
        void* peek_tramp = nullptr;
        if (install_site_detour(base, 0x44CCBA0u, peek_prologue.data(), peek_prologue.size(),
                                reinterpret_cast<void*>(&pengvin_phone_peek_detour), &peek_tramp)) {
            g_phone_peek_trampoline.store(peek_tramp, std::memory_order_release);
            g_game_ui_hooks.push_back(at(0x44CCBA0u));
            peek_hook_ok = true;
            log_msg(VISE_LOG_INFO, "game ui: phone peek hook installed");
        } else {
            log_msg(VISE_LOG_WARN, "game ui: phone peek hook not installed");
        }
    }
    vise::core::game_ui_set_phone_events_ready(*g_game_ui, peek_hook_ok);
    vise::core::game_ui_set_phone_contacts_ready(*g_game_ui, peek_hook_ok);

    // 7. Phone item source hook (for custom contacts list).
    bool item_source_ok = false;
    if (phone_ok && peek_hook_ok && g_game_ui->phone_item_source_symbols_ok) {
        constexpr std::array<uint8_t, 18> item_source_prologue = {
            0x56, 0x57, 0x55, 0x53, 0x48, 0x81, 0xEC, 0xF8, 0x00,
            0x00, 0x00, 0x83, 0xB9, 0x38, 0x01, 0x00, 0x00, 0x00,
        };
        void* is_tramp = nullptr;
        if (install_site_detour(base, 0x023039C0u, item_source_prologue.data(),
                                item_source_prologue.size(),
                                reinterpret_cast<void*>(&vise::core::game_ui_phone_item_source_request),
                                &is_tramp)) {
            vise::core::game_ui_phone_item_source_original().store(is_tramp, std::memory_order_release);
            g_game_ui_hooks.push_back(at(0x023039C0u));
            item_source_ok = true;
            log_msg(VISE_LOG_INFO, "game ui: phone item source hook installed");
        } else {
            log_msg(VISE_LOG_WARN, "game ui: phone item source hook not installed");
        }
    }
    vise::core::game_ui_set_phone_item_source_ready(*g_game_ui, item_source_ok);

    // 8. Pause rows hooks (optional, rolled back cleanly if any collides). The rows need the text lookup only; the
    // alert page a row can open checks page_ready itself.
    if (!g_game_ui->pause_symbols_ok) {
        g_pause_hook_failure_reason = "pause menu symbols not resolved for this build";
        log_msg(VISE_LOG_WARN, "game ui: pause menu hooks skipped: " + g_pause_hook_failure_reason);
    } else if (!text_hook_ok) {
        g_pause_hook_failure_reason = "text lookup hook (0x37580d0) not installed";
        log_msg(VISE_LOG_WARN, "game ui: pause menu hooks skipped: " + g_pause_hook_failure_reason);
    } else {
        constexpr std::array<uint8_t, 19> parse_prologue = {
            0x55, 0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54, 0x56,
            0x57, 0x53, 0x48, 0x81, 0xEC, 0xA8, 0x00, 0x00, 0x00,
        };
        constexpr std::array<uint8_t, 18> attach_prologue = {
            0x41, 0x57, 0x41, 0x56, 0x56, 0x57, 0x53, 0x48, 0x83,
            0xEC, 0x50, 0x80, 0xB9, 0x7E, 0x01, 0x00, 0x00, 0x00,
        };
        constexpr std::array<uint8_t, 15> send_prologue = {
            0x56, 0x57, 0x48, 0x83, 0xEC, 0x28, 0x48, 0x8B,
            0x01, 0x48, 0x89, 0xD6, 0x48, 0x89, 0xCF,
        };
        constexpr std::array<uint8_t, 16> route_prologue = {
            0x56, 0x57, 0x53, 0x48, 0x83, 0xEC, 0x30, 0x48,
            0x89, 0xCF, 0x48, 0x89, 0xD6, 0x8B, 0x49, 0x1C,
        };
        void* parse_tramp = nullptr;
        void* attach_tramp = nullptr;
        void* send_tramp = nullptr;
        void* route_tramp = nullptr;
        const bool p1 = install_site_detour(
            base, 0x4062610u, parse_prologue.data(), parse_prologue.size(),
            reinterpret_cast<void*>(&vise::core::game_ui_pause_parse_array), &parse_tramp);
        const bool p2 = p1 && install_site_detour(
            base, 0x57E5AB0u, attach_prologue.data(), attach_prologue.size(),
            reinterpret_cast<void*>(&vise::core::game_ui_pause_attach), &attach_tramp);
        const bool p3 = p2 && install_site_detour(
            base, 0x591110u, send_prologue.data(), send_prologue.size(),
            reinterpret_cast<void*>(&vise::core::game_ui_pause_send), &send_tramp);
        const bool p4 = p3 && install_site_detour(
            base, 0x22BEE30u, route_prologue.data(), route_prologue.size(),
            reinterpret_cast<void*>(&vise::core::game_ui_pause_route), &route_tramp);
        if (p1 && p2 && p3 && p4) {
            auto& tr = vise::core::game_ui_pause_trampolines();
            tr.parse.store(parse_tramp, std::memory_order_release);
            tr.attach.store(attach_tramp, std::memory_order_release);
            tr.send.store(send_tramp, std::memory_order_release);
            tr.route.store(route_tramp, std::memory_order_release);
            vise::core::game_ui_set_pause_ready(*g_game_ui, true);
            g_game_ui_hooks.push_back(at(0x4062610u));
            g_game_ui_hooks.push_back(at(0x57E5AB0u));
            g_game_ui_hooks.push_back(at(0x591110u));
            g_game_ui_hooks.push_back(at(0x22BEE30u));
            log_msg(VISE_LOG_INFO, "game ui: pause menu hooks installed");
#ifdef _WIN32
            uint8_t route_bytes[16];
            std::copy(route_prologue.begin(), route_prologue.end(), route_bytes);
            // Plugins with a pause menu page of their own share this one with VISE, if they know it as VISE's.
            if (!pengvin_vise_windows_shape(at(0x22BEE30u), route_bytes))
                log_msg(VISE_LOG_WARN, "game ui: plugins may not know the pause menu hook as VISE's");
#endif
        } else {
            if (!p1) {
                g_pause_hook_failure_reason =
                    "parse_array (0x4062610) hook failed: " +
                    describe_detour_failure(base, 0x4062610u, parse_prologue.data(), parse_prologue.size());
            } else if (!p2) {
                g_pause_hook_failure_reason =
                    "attach (0x57e5ab0) hook failed: " +
                    describe_detour_failure(base, 0x57E5AB0u, attach_prologue.data(), attach_prologue.size());
            } else if (!p3) {
                g_pause_hook_failure_reason =
                    "send (0x591110) hook failed: " +
                    describe_detour_failure(base, 0x591110u, send_prologue.data(), send_prologue.size());
            } else {
                g_pause_hook_failure_reason =
                    "route (0x22bee30) hook failed: " +
                    describe_detour_failure(base, 0x22BEE30u, route_prologue.data(), route_prologue.size());
            }
            if (p3) remove_site_detour(at(0x591110u));
            if (p2) remove_site_detour(at(0x57E5AB0u));
            if (p1) remove_site_detour(at(0x4062610u));
            vise::core::game_ui_set_pause_ready(*g_game_ui, false);
            log_msg(VISE_LOG_WARN, "game ui: pause menu hooks not installed: " + g_pause_hook_failure_reason);
        }
    }

    // 9. Settings rows hooks.
    if (g_game_ui->settings_symbols_ok && text_hook_ok) {
        constexpr std::array<uint8_t, 19> count_prologue = {
            0x41, 0x56, 0x56, 0x57, 0x53, 0x48, 0x83, 0xEC, 0x28, 0x48,
            0x89, 0xCF, 0x48, 0x8B, 0x89, 0x20, 0x02, 0x00, 0x00,
        };
        constexpr std::array<uint8_t, 19> change_prologue = {
            0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54, 0x56, 0x57,
            0x55, 0x53, 0x48, 0x81, 0xEC, 0x38, 0x07, 0x00, 0x00,
        };
        void* count_tramp = nullptr;
        void* change_tramp = nullptr;
        const bool s1 = install_site_detour(
            base, 0x239E0A0u, count_prologue.data(), count_prologue.size(),
            reinterpret_cast<void*>(&vise::core::game_ui_settings_section_count), &count_tramp);
        const bool s2 = s1 && install_site_detour(
            base, 0x23A7A20u, change_prologue.data(), change_prologue.size(),
            reinterpret_cast<void*>(&vise::core::game_ui_settings_value_change), &change_tramp);
        if (s1 && s2) {
            vise::core::game_ui_settings_hook_install(count_tramp, change_tramp);
            g_game_ui->game.settings_value_change =
                reinterpret_cast<void (VISE_GAME_CALL *)(void*, void*)>(change_tramp);
            vise::core::game_ui_set_settings_ready(*g_game_ui, true);
            g_game_ui_hooks.push_back(at(0x239E0A0u));
            g_game_ui_hooks.push_back(at(0x23A7A20u));
        } else {
            if (s1) remove_site_detour(at(0x239E0A0u));
            vise::core::game_ui_set_settings_ready(*g_game_ui, false);
        }
    }

    // Native Settings pages require all eight verified sites. Keep the original
    // settings rows working independently when another mod owns one of them.
    if (text_hook_ok && g_game_ui->settings_ready && g_game_ui->settings_pages_symbols_ok) {
        auto& tr = vise::core::game_ui_settings_pages_trampolines();
        struct PageHook {
            uint32_t rva;
            std::array<uint8_t, 16> expected;
            void* handler;
            std::atomic<void*>& original;
            size_t prefix; // complete instructions, also the menu patch length at shared sites
            bool shared;
        };
        const PageHook hooks[] = {
            {0x23A5590u, {0x56, 0x57, 0x48, 0x83, 0xEC, 0x58, 0x48, 0x89, 0xCE, 0x48, 0x81, 0xC1, 0xD8, 0x0E, 0x00, 0x00},
             reinterpret_cast<void*>(&vise::core::game_ui_settings_fill_tabs), tr.fill_tabs, 6, true},
            {0x239D470u, {0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54, 0x56, 0x57, 0x55, 0x53, 0x48, 0x81, 0xEC, 0xB8},
             reinterpret_cast<void*>(&vise::core::game_ui_settings_fill_rows), tr.fill_rows, 8, true},
            {0x23ACCD0u, {0x56, 0x57, 0x48, 0x83, 0xEC, 0x28, 0x48, 0x89, 0xCE, 0x48, 0x8D, 0x7C, 0x24, 0x24, 0x48, 0x81},
             reinterpret_cast<void*>(&vise::core::game_ui_settings_press_a), tr.press_a, 6, true},
            {0x23A3420u, {0x56, 0x57, 0x48, 0x83, 0xEC, 0x48, 0x48, 0x8D, 0x7C, 0x24, 0x30, 0x48, 0x89, 0xCE, 0x48, 0x8D},
             reinterpret_cast<void*>(&vise::core::game_ui_settings_value_changed), tr.value_changed, 6, false},
            {0x23A6F10u, {0x56, 0x48, 0x83, 0xEC, 0x50, 0x48, 0x89, 0xCE, 0x48, 0x8D, 0x4C, 0x24, 0x28, 0x4C, 0x8D, 0x44},
             reinterpret_cast<void*>(&vise::core::game_ui_settings_restore_all), tr.restore_all, 8, true},
            {0x23A70B0u, {0x56, 0x57, 0x48, 0x83, 0xEC, 0x58, 0x48, 0x8D, 0x44, 0x24, 0x28, 0x4C, 0x8D, 0x44, 0x24, 0x38},
             reinterpret_cast<void*>(&vise::core::game_ui_settings_restore_one), tr.restore_one, 6, true},
            {0x22EAF80u, {0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54, 0x56, 0x57, 0x55, 0x53, 0x48, 0x81, 0xEC, 0x88},
             reinterpret_cast<void*>(&vise::core::game_ui_settings_to_text), tr.to_text, 8, false},
            {0x23A5BF0u, {0x56, 0x48, 0x83, 0xEC, 0x20, 0x80, 0xB9, 0x8C, 0x1B, 0x00, 0x00, 0x01, 0x48, 0x89, 0xCE, 0x75},
             reinterpret_cast<void*>(&vise::core::game_ui_settings_update), tr.update, 5, false},
        };
        const size_t start = g_page_hooks.size();
        for (const auto& hook : hooks) {
            auto** original = reinterpret_cast<void**>(&hook.original);
            // The 16-byte upstream signatures can end mid-instruction. Check
            // all bytes against the image, then relocate only a whole prefix.
            const auto site = at(hook.rva);
            std::array<uint8_t, 16> stock{}, live{};
            const bool verified = pengvin_vise_title_code(site, stock.data(), stock.size()) &&
                                  stock == hook.expected;
            bool ok = verified && install_site_detour(base, hook.rva, stock.data(), hook.prefix,
                                                       hook.handler, original);
            // PengVIn's Settings menu installs an inline jump before mods load.
            // Match its E9, padding and unchanged suffix, then ask the chain to
            // relocate that exact jump. Never overwrite an unchecked entry.
            if (!ok && verified && hook.shared && PENGVIN_VISE_HOST_WITH(detours) &&
                g_host->memory.read &&
                g_host->memory.read(base + hook.rva, live.data(), live.size()) &&
                live[0] == 0xE9 &&
                std::all_of(live.begin() + 5, live.begin() + hook.prefix,
                            [](uint8_t byte) { return byte == 0x90; }) &&
                std::equal(live.begin() + hook.prefix, live.end(), stock.begin() + hook.prefix)) {
                ok = install_site_detour(base, hook.rva, live.data(), 5, hook.handler, original);
            }
            if (!ok) {
                char location[64];
                std::snprintf(location, sizeof(location), "game ui: Settings hook +0x%X: ", hook.rva);
                log_msg(VISE_LOG_WARN, std::string(location) +
                        (verified ? describe_detour_failure(base, hook.rva, stock.data(), hook.prefix)
                                  : "title signature mismatch"));
                break;
            }
            g_page_hooks.emplace_back(site, &hook.original);
        }
        if (g_page_hooks.size() - start == std::size(hooks)) {
            vise::core::game_ui_set_settings_pages_ready(*g_game_ui, true);
            log_msg(VISE_LOG_INFO, "game ui: native Settings page hooks installed");
        } else {
            remove_page_hooks_since(start);
            log_msg(VISE_LOG_WARN, "game ui: native Settings page hooks unavailable");
        }
    }

    // 10. Radio parser hook.
    bool radio_ok = false;
    if (g_game_ui->radio_symbols_ok) {
        constexpr std::array<uint8_t, 18> radio_prologue = {
            0x56, 0x57, 0x53, 0x48, 0x81, 0xEC, 0xC0, 0x00, 0x00,
            0x00, 0x48, 0x8D, 0x5C, 0x24, 0x28, 0x48, 0x89, 0xCF,
        };
        void* radio_tramp = nullptr;
        if (install_site_detour(base, 0x5B23F90u, radio_prologue.data(), radio_prologue.size(),
                                reinterpret_cast<void*>(&vise::core::game_ui_radio_parser),
                                &radio_tramp)) {
            vise::core::game_ui_radio_hook_install(radio_tramp);
            g_game_ui_hooks.push_back(at(0x5B23F90u));
            radio_ok = true;
        }
    }
    vise::core::game_ui_set_radio_ready(*g_game_ui, radio_ok);

    // 11. Map style hooks (search detour + style set test call-site hook).
    bool map_ok = false;
    if (g_game_ui->map_symbols_ok) {
        constexpr std::array<uint8_t, 6> search_prologue = {
            0x56, 0x66, 0x85, 0xD2, 0x74, 0x4D,
        };
        constexpr std::array<uint8_t, 5> style_test_call = {
            0xE8, 0xB4, 0x8E, 0x77, 0xFD,
        };
        void* search_tramp = nullptr;
        const bool search_ok = install_site_detour(
            base, 0x13CAC80u, search_prologue.data(), search_prologue.size(),
            reinterpret_cast<void*>(&vise::core::game_ui_map_style_search), &search_tramp);
        std::string hook_error;
        if (!search_ok)
            hook_error = describe_detour_failure(base, 0x13CAC80u, search_prologue.data(),
                                                 search_prologue.size());
        // Staged last: a single site that is either staged or not, so no partial state to undo.
        const auto test_err = search_ok
            ? install_call_site_hook(base, 0x2A5D487u, style_test_call,
                                     reinterpret_cast<void*>(&vise::core::game_ui_map_style_shown),
                                     vise::core::game_ui_map_style_test_original())
            : vise_port::CallSiteError::none;
        const bool test_ok = search_ok && test_err == vise_port::CallSiteError::none;
        if (search_ok && !test_ok)
            hook_error = std::string("style set test call site: ") +
                         vise_port::call_site_error_text(test_err);
        if (search_ok && test_ok) {
            g_game_ui_hooks.push_back(at(0x13CAC80u));
            map_ok = true;
            log_msg(VISE_LOG_INFO, "game ui: map style search and style set test hooks installed");
        } else {
            if (search_ok) remove_site_detour(at(0x13CAC80u));
            log_msg(VISE_LOG_WARN,
                    "game ui: map style hooks not installed: search=" +
                        std::to_string(search_ok ? 1 : 0) + " style_test=" +
                        std::to_string(test_ok ? 1 : 0) + " error=" + hook_error);
        }
    }
    vise::core::game_ui_set_map_ready(*g_game_ui, map_ok);

    // 12. Map sprite lookup + sizing detours.
    bool map_sprites_ok = false;
    bool map_list_sprites_ok = false;
    bool map_sizing_ok = false;
    if (g_game_ui->map_sprites_symbols_ok) {
        constexpr std::array<uint8_t, 8> sprite_lookup_prologue = {
            0x56, 0x0F, 0xB7, 0x15, 0x78, 0x72, 0xCD, 0x07,
        };
        constexpr std::array<uint8_t, 7> sprite_setter_prologue = {
            0x56, 0x57, 0x53, 0x48, 0x83, 0xEC, 0x30,
        };
        void* lookup_tramp = nullptr;
        map_sprites_ok = install_site_detour(
            base, 0x1CC3750u, sprite_lookup_prologue.data(), sprite_lookup_prologue.size(),
            reinterpret_cast<void*>(&vise::core::game_ui_map_sprite_lookup), &lookup_tramp);
        if (map_sprites_ok) {
            vise::core::game_ui_map_sprite_lookup_original().store(lookup_tramp, std::memory_order_release);
            g_game_ui_hooks.push_back(at(0x1CC3750u));
            map_list_sprites_ok = g_game_ui->map_list_sprites_symbols_ok;
            if (g_game_ui->map_sizing_symbols_ok) {
                void* setter_tramp = nullptr;
                map_sizing_ok = install_site_detour(
                    base, 0x13017A0u, sprite_setter_prologue.data(), sprite_setter_prologue.size(),
                    reinterpret_cast<void*>(&vise::core::game_ui_map_set_sprite), &setter_tramp);
                if (map_sizing_ok) {
                    vise::core::game_ui_map_sprite_setter_original().store(setter_tramp, std::memory_order_release);
                    g_game_ui_hooks.push_back(at(0x13017A0u));
                } else {
                    log_msg(VISE_LOG_WARN, "game ui: map blip sizing hook not installed: " +
                                               describe_detour_failure(base, 0x13017A0u,
                                                                       sprite_setter_prologue.data(),
                                                                       sprite_setter_prologue.size()));
                }
            }
            log_msg(VISE_LOG_INFO,
                    "game ui: map sprite hooks installed (lookup=1 list=" +
                        std::to_string(map_list_sprites_ok ? 1 : 0) +
                        " sizing=" + std::to_string(map_sizing_ok ? 1 : 0) + ")");
        } else {
            log_msg(VISE_LOG_WARN, "game ui: map sprite lookup hook not installed: " +
                                       describe_detour_failure(base, 0x1CC3750u,
                                                               sprite_lookup_prologue.data(),
                                                               sprite_lookup_prologue.size()));
        }
    }
    vise::core::game_ui_set_map_sprites_ready(*g_game_ui, map_sprites_ok,
                                              map_list_sprites_ok, map_sizing_ok);

    // 13. Map filter row detours + call-site hooks.
    bool map_rows_ok = false;
    bool map_row_colour_ok = false;
    if (map_ok && phone_ok && text_hook_ok && g_game_ui->map_rows_symbols_ok) {
        auto& tr = vise::core::game_ui_map_row_trampolines();
        constexpr std::array<uint8_t, 10> cat_setter_prologue = {
            0x56, 0x57, 0x53, 0x4C, 0x8B, 0x0D, 0x3E, 0x1B, 0x64, 0x06,
        };
        constexpr std::array<uint8_t, 5> cat_test_0_call = {0xE8, 0xE3, 0xB4, 0xC6, 0xFA};
        constexpr std::array<uint8_t, 5> cat_test_1_call = {0xE8, 0x1F, 0x46, 0x14, 0xFB};
        constexpr std::array<uint8_t, 5> first_search_0_call = {0xE8, 0x9F, 0x5C, 0x7C, 0xFF};
        constexpr std::array<uint8_t, 5> first_search_1_call = {0xE8, 0x34, 0x5C, 0x7C, 0xFF};
        constexpr std::array<uint8_t, 5> first_search_2_call = {0xE8, 0xD6, 0x5B, 0x7C, 0xFF};
        constexpr std::array<uint8_t, 5> second_search_call = {0xE8, 0x58, 0x5D, 0x7C, 0xFF};
        constexpr std::array<uint8_t, 5> record_search_call = {0xE8, 0x67, 0x61, 0x44, 0x03};
        constexpr std::array<uint8_t, 5> push_call = {0xE8, 0xFD, 0x52, 0xC8, 0xFE};
        constexpr std::array<uint8_t, 18> register_type_prologue = {
            0x56, 0x48, 0x83, 0xEC, 0x30, 0x83, 0x79, 0x10, 0x00,
            0x48, 0x89, 0xCE, 0x0F, 0x88, 0x8C, 0x00, 0x00, 0x00,
        };
        constexpr std::array<uint8_t, 10> event_deliver_prologue = {
            0x56, 0x57, 0x53, 0x48, 0x81, 0xEC, 0xF0, 0x00, 0x00, 0x00,
        };
        constexpr std::array<uint8_t, 5> invoke_call = {0xE8, 0x49, 0x7B, 0x87, 0xFE};
        constexpr std::array<uint8_t, 5> row_colour_call = {0xE8, 0x4A, 0x00, 0x00, 0x00};

        // The call sites are staged pre-boot patches that can not be taken out again (see
        // call_site_hook.hpp), so they go last: every site is checked and given its stub first, then
        // the three removable detours, and only then is anything staged.
        const vise_port::CallSiteSpec row_sites[] = {
            {0x556AE58u, cat_test_0_call,
             reinterpret_cast<void*>(&vise::core::game_ui_map_cat_shown_0), &tr.cat_test_0},
            {0x5091D1Cu, cat_test_1_call,
             reinterpret_cast<void*>(&vise::core::game_ui_map_cat_shown_1), &tr.cat_test_1},
            {0x2B1822Cu, first_search_0_call,
             reinterpret_cast<void*>(&vise::core::game_ui_map_row_search_shown_0), &tr.first_search_0},
            {0x2B18297u, first_search_1_call,
             reinterpret_cast<void*>(&vise::core::game_ui_map_row_search_shown_1), &tr.first_search_1},
            {0x2B182F5u, first_search_2_call,
             reinterpret_cast<void*>(&vise::core::game_ui_map_row_search_shown_2), &tr.first_search_2},
            {0x2B18173u, second_search_call,
             reinterpret_cast<void*>(&vise::core::game_ui_map_row_search_highlight), &tr.second_search},
            {0x22AD5A4u, record_search_call,
             reinterpret_cast<void*>(&vise::core::game_ui_map_row_record_search), &tr.record_search},
            {0x3E9590Eu, push_call,
             reinterpret_cast<void*>(&vise::core::game_ui_map_row_push), &tr.push},
            {0x2303B62u, invoke_call,
             reinterpret_cast<void*>(&vise::core::game_ui_map_row_invoke), &tr.invoke},
        };
        const auto site_text = [](uint32_t rva) {
            char buf[16];
            std::snprintf(buf, sizeof(buf), "0x%X", rva);
            return std::string(buf);
        };
        std::string hook_error;
        std::vector<vise_port::PreparedCallSite> prepared;
        const auto prep = vise_port::prepare_call_site_group(g_host->memory, g_host->hooks, base,
                                                             row_sites, prepared);
        if (!prep.ok())
            hook_error = "call site rva=" + site_text(row_sites[prep.failed].rva) + ": " +
                         vise_port::call_site_error_text(prep.error) + " (nothing staged)";

        void* cat_tramp = nullptr;
        void* reg_type_tramp = nullptr;
        void* deliver_tramp = nullptr;
        const bool d1 = prep.ok() && install_site_detour(
            base, 0x1586310u, cat_setter_prologue.data(), cat_setter_prologue.size(),
            reinterpret_cast<void*>(&vise::core::game_ui_map_cat_set), &cat_tramp);
        if (d1) tr.cat_setter.store(cat_tramp, std::memory_order_release);
        else if (prep.ok())
            hook_error = "cat setter detour: " + describe_detour_failure(base, 0x1586310u,
                cat_setter_prologue.data(), cat_setter_prologue.size());
        const bool d2 = d1 && install_site_detour(
            base, 0x44CD140u, register_type_prologue.data(), register_type_prologue.size(),
            reinterpret_cast<void*>(&vise::core::game_ui_map_row_register_type), &reg_type_tramp);
        if (d2) tr.register_type.store(reg_type_tramp, std::memory_order_release);
        else if (d1)
            hook_error = "register type detour: " + describe_detour_failure(base, 0x44CD140u,
                register_type_prologue.data(), register_type_prologue.size());
        const bool d3 = d2 && install_site_detour(
            base, 0xB449B0u, event_deliver_prologue.data(), event_deliver_prologue.size(),
            reinterpret_cast<void*>(&vise::core::game_ui_map_row_event_deliver), &deliver_tramp);
        if (d3) tr.event_deliver.store(deliver_tramp, std::memory_order_release);
        else if (d2)
            hook_error = "event deliver detour: " + describe_detour_failure(base, 0xB449B0u,
                event_deliver_prologue.data(), event_deliver_prologue.size());

        if (!d3)
            vise_port::release_call_sites(prepared);
        const auto staged = d3 ? vise_port::stage_call_site_group(g_host->hooks, prepared)
                               : vise_port::CallSiteResult{};
        const bool calls_ok = d3 && staged.ok();
        if (d3 && !staged.ok()) {
            hook_error = "call site rva=" + site_text(prepared[staged.failed].rva) + ": " +
                         vise_port::call_site_error_text(staged.error);
            if (staged.staged > 0u) {
                // PengVIn has no call to unstage a patch: these stay for the session. Their detours
                // pass every call to the title's own target, since map rows are never published.
                hook_error += "; staged and left in place (pass-through):";
                for (std::size_t i = 0; i < staged.staged; ++i)
                    hook_error += " " + site_text(prepared[i].rva);
            }
        }
        if (calls_ok) {
            g_game_ui_hooks.push_back(at(0x1586310u));
            g_game_ui_hooks.push_back(at(0x44CD140u));
            g_game_ui_hooks.push_back(at(0xB449B0u));
            map_rows_ok = true;
            if (g_game_ui->map_row_colours_symbols_ok) {
                const auto colour_err = install_call_site_hook(
                    base, 0x591A21u, row_colour_call,
                    reinterpret_cast<void*>(&vise::core::game_ui_map_row_colour),
                    tr.row_colour);
                map_row_colour_ok = colour_err == vise_port::CallSiteError::none;
                if (!map_row_colour_ok)
                    log_msg(VISE_LOG_WARN, std::string("game ui: map row colour hook not installed: ") +
                                               vise_port::call_site_error_text(colour_err));
            }
            log_msg(VISE_LOG_INFO,
                    std::string("game ui: map filter row hooks installed (colour=") +
                        (map_row_colour_ok ? "1" : "0") + ")");
        } else {
            if (d3) remove_site_detour(at(0xB449B0u));
            if (d2) remove_site_detour(at(0x44CD140u));
            if (d1) remove_site_detour(at(0x1586310u));
            log_msg(VISE_LOG_WARN, "game ui: map filter row hooks not installed: error=" + hook_error);
        }
    }
    // Upstream: map_rows_peek_only = peek_hook_ok && !using_script_thread_hook. PengVIn's tick runs
    // on the title's script thread and calls game_ui_game_thread_tick every frame (pengvin_vise_tick),
    // which is what upstream's script-thread hook does, so the peek hook never has to run the game
    // thread tick: peek_only stays false. Due rows are still drained only from the peek hook
    // (game_ui_map_rows_tick), so the rows need it; upstream's
    // `peek_hook_ok || using_script_thread_hook` would let them go ready with nothing draining them.
    g_game_ui->map_rows_peek_only = false;
    vise::core::game_ui_set_map_rows_ready(*g_game_ui, map_rows_ok && peek_hook_ok,
                                           map_row_colour_ok);

    g_real_game_ui_api = vise::core::make_game_ui_api(*g_game_ui);
    if (g_real_game_ui_api) {
        g_wrapped_game_ui_api = *g_real_game_ui_api;
        g_wrapped_game_ui_api.picture_load = &folder_picture_load;
        g_wrapped_game_ui_api.picture_rgba = &folder_picture_rgba;
        g_wrapped_game_ui_api.picture_release = &folder_picture_release;
        g_wrapped_game_ui_api.phone_app_add = &folder_phone_app_add;
        g_wrapped_game_ui_api.phone_app_remove = &folder_phone_app_remove;
        g_wrapped_game_ui_api.phone_app_poll = &folder_phone_app_poll;
        g_wrapped_game_ui_api.phone_app_lock = &folder_phone_app_lock;
        g_wrapped_game_ui_api.phone_app_dot = &folder_phone_app_dot;
        g_native_bridge_game_ui_api = g_wrapped_game_ui_api;
        g_native_bridge_game_ui_api.phone_app_add = &folder_phone_app_add_native;
        g_game_ui_api = &g_wrapped_game_ui_api;
        g_native_game_ui_api = &g_native_bridge_game_ui_api;
    } else {
        g_game_ui_api = nullptr;
        g_native_game_ui_api = nullptr;
    }
    log_msg(VISE_LOG_INFO, std::string("game ui surfaces: ") + g_game_ui->status_text.data());
}

// ---- Overlay -> vise_draw_api_v1 and vise_luau_ui_bridge_v1 ----

struct OverlayContext {
    const pengvin_overlay_t* surface = nullptr; // OverlayUi's recording surface, during an overlay frame
    const pengvin_overlay_t* hud_surface = nullptr; // the host's surface, during the HUD pass before that frame
    uint64_t* hud_clip_depth = nullptr; // the HUD pass's open clip rects, which its scope closes after a callback
    std::atomic<std::thread::id> frame_thread{};
    vise::port::OverlayUi ui;
    vise::port::ScriptFonts fonts;

    OverlayContext()
    {
        ui.set_font_hook(&fonts); // widget labels follow vise.ui.push_font
        ui.set_log([](std::string_view msg) { log_msg(VISE_LOG_WARN, msg); });
        fonts.set_log([](std::string_view msg) { log_msg(VISE_LOG_INFO, msg); });
    }
};

OverlayContext g_overlay_ctx;
// Native plugins' register_ui tabs get a Dear ImGui context of their own (vise_core_get_imgui_context),
// drawn after the recorded OverlayUi windows and before VISE Menu.
vise::port::PluginImGuiHost g_plugin_imgui;
// Who wants PengVIn's typed text (pengvin_vise_set_want_text): 1 VISE Menu, 2 plugin ImGui, 4 a script
// slider's text field. The host hears the union.
std::atomic<uint32_t> g_want_text_mask{0u};
std::atomic<bool> g_imgui_wants_mouse{false};
std::atomic<bool> g_imgui_keyboard_focus{false};

// The surface to draw on, but only on the overlay's render thread inside a frame: the Windows bridge only works
// inside its ImGui frame, and the recording surface and fonts belong to that thread.
const pengvin_overlay_t* frame_surface(OverlayContext* o) noexcept
{
    if (!o || o->frame_thread.load(std::memory_order_acquire) != std::this_thread::get_id())
        return nullptr;
    return o->surface;
}

// For what draws or measures but is no widget. Plugins also use the bridge in register_hud callbacks, as on
// Windows, where one ImGui frame spans the HUD pass and the windows. Windows and widgets stay in the overlay frame.
const pengvin_overlay_t* draw_surface(OverlayContext* o) noexcept
{
    if (const auto* s = frame_surface(o))
        return s;
    if (!o || o->frame_thread.load(std::memory_order_acquire) != std::this_thread::get_id())
        return nullptr;
    return o->hud_surface;
}

// Frees a canvas off the overlay pass's thread or outside a pass, where canvas_destroy cannot: through
// session.canvas_release on hosts that have it (gone from the next pass on). False on older hosts, where
// the canvas stays until VISE closes.
bool release_canvas_off_frame(uint32_t id) noexcept
{
    const pengvin_host_api_t* const host = PENGVIN_VISE_HOST_WITH(session);
    return host && id != 0u && host->session.canvas_release(host->session.ctx, id);
}

// The game's UI atlas (vise.ui.draw_game_atlas). The game thread stores a copy; the next overlay frame uploads it
// to a canvas and drops the copy.
struct GameAtlasOverlay {
    std::mutex mutex; // pending_rgba, width, height, stored_w, stored_h
    std::vector<uint8_t> pending_rgba;
    uint32_t width = 0u;
    uint32_t height = 0u;
    uint32_t stored_w = 0u; // the last atlas stored, uploaded or not
    uint32_t stored_h = 0u;
    std::atomic<bool> pending{false};
    std::atomic<bool> failed{false}; // the last upload failed; the next store tries again
    // Overlay thread only.
    uint32_t canvas_id = 0u;
    uint32_t canvas_w = 0u;
    uint32_t canvas_h = 0u;
    bool failure_logged = false;
};

GameAtlasOverlay g_game_atlas_overlay;

// Dx12ImGuiOverlay::upload_game_atlas: the same atlas again (same size, already there or on its way) is not copied.
bool store_overlay_game_atlas(const uint8_t* rgba, uint32_t width, uint32_t height) noexcept
{
    if (!rgba || !vise::core::validate_static_atlas_dimensions(width, height))
        return false;
    const std::size_t bytes = static_cast<std::size_t>(width) * static_cast<std::size_t>(height) * 4u;
    auto& ga = g_game_atlas_overlay;
    try {
        std::scoped_lock lock(ga.mutex);
        if (ga.stored_w == width && ga.stored_h == height && !ga.failed.load(std::memory_order_acquire))
            return true;
        ga.pending_rgba.assign(rgba, rgba + bytes);
        ga.width = width;
        ga.height = height;
        ga.stored_w = width;
        ga.stored_h = height;
        ga.failed.store(false, std::memory_order_release);
        ga.pending.store(true, std::memory_order_release);
        return true;
    } catch (...) {
        return false;
    }
}

// Start of an overlay frame: puts a newly stored atlas on a canvas. Nothing to do on most frames.
void upload_game_atlas(const pengvin_overlay_t& s) noexcept
{
    auto& ga = g_game_atlas_overlay;
    if (!ga.pending.exchange(false, std::memory_order_acq_rel))
        return;
    std::vector<uint8_t> rgba;
    uint32_t w = 0u, h = 0u;
    {
        std::scoped_lock lock(ga.mutex);
        rgba.swap(ga.pending_rgba);
        w = ga.width;
        h = ga.height;
    }
    char msg[160];
    if (!s.canvas_create || !s.canvas_update) {
        ga.failed.store(true, std::memory_order_release);
        if (!ga.failure_logged) {
            ga.failure_logged = true;
            log_msg(VISE_LOG_WARN, "draw_game_atlas: PengVIn's overlay has no canvas_create/canvas_update");
        }
        return;
    }
    if (ga.canvas_id != 0u && (ga.canvas_w != w || ga.canvas_h != h)) {
        if (s.canvas_destroy)
            s.canvas_destroy(s.ctx, ga.canvas_id);
        ga.canvas_id = 0u;
    }
    const bool created = ga.canvas_id == 0u;
    const uint32_t id = created ? s.canvas_create(s.ctx, w, h) : ga.canvas_id;
    if (id == 0u || s.canvas_update(s.ctx, id, rgba.data(), rgba.size(), w * 4u) == 0) {
        if (id != 0u && s.canvas_destroy)
            s.canvas_destroy(s.ctx, id);
        ga.canvas_id = 0u;
        ga.failed.store(true, std::memory_order_release);
        if (!ga.failure_logged) {
            ga.failure_logged = true;
            std::snprintf(msg, sizeof(msg), "draw_game_atlas: PengVIn refused the %ux%u game atlas canvas (%s)", w, h,
                          id == 0u ? "canvas_create" : "canvas_update");
            log_msg(VISE_LOG_WARN, msg);
        }
        return;
    }
    ga.canvas_id = id;
    ga.canvas_w = w;
    ga.canvas_h = h;
    std::snprintf(msg, sizeof(msg), "draw_game_atlas: game atlas %ux%u uploaded to canvas %u", w, h, id);
    log_msg(VISE_LOG_INFO, msg);
}

struct HudDrawState {
    const pengvin_overlay_t* surface = nullptr;
    uint64_t clip_depth = 0u;
    std::thread::id thread = std::this_thread::get_id(); // the overlay pass's
};

void VISE_CALL hud_draw_rect(void* ctx, float x, float y, float w, float h,
                             float r, float g, float b, float a, float rounding)
{
    auto* st = static_cast<HudDrawState*>(ctx);
    const auto* s = st ? st->surface : nullptr;
    if (s && s->rect)
        s->rect(s->ctx, x, y, w, h, r, g, b, a, rounding);
}

void VISE_CALL hud_draw_rect_outline(void* ctx, float x, float y, float w, float h,
                                     float r, float g, float b, float a,
                                     float rounding, float thickness)
{
    auto* st = static_cast<HudDrawState*>(ctx);
    const auto* s = st ? st->surface : nullptr;
    if (s && s->outline)
        s->outline(s->ctx, x, y, w, h, r, g, b, a, rounding, thickness);
}

void VISE_CALL hud_draw_line(void* ctx, float x1, float y1, float x2, float y2,
                             float r, float g, float b, float a, float thickness)
{
    auto* st = static_cast<HudDrawState*>(ctx);
    const auto* s = st ? st->surface : nullptr;
    if (s && s->line)
        s->line(s->ctx, x1, y1, x2, y2, r, g, b, a, thickness);
}

void VISE_CALL hud_draw_text(void* ctx, float x, float y, vise_str_view_t text,
                             float font_scale, float r, float g, float b, float a, int32_t align)
{
    auto* st = static_cast<HudDrawState*>(ctx);
    const auto* s = st ? st->surface : nullptr;
    if (s && s->text && text.data && text.len > 0) {
        s->text(s->ctx, x, y,
                pengvin_utf8_t{reinterpret_cast<const uint8_t*>(text.data), text.len},
                font_scale > 0.0f ? font_scale : 1.0f, r, g, b, a, align);
    }
}

void VISE_CALL hud_measure_text(void* ctx, vise_str_view_t text, float font_scale,
                                float* out_w, float* out_h)
{
    auto* st = static_cast<HudDrawState*>(ctx);
    const auto* s = st ? st->surface : nullptr;
    if (s && s->measure && text.data && text.len > 0) {
        s->measure(s->ctx,
                   pengvin_utf8_t{reinterpret_cast<const uint8_t*>(text.data), text.len},
                   font_scale > 0.0f ? font_scale : 1.0f, out_w, out_h);
    } else {
        if (out_w) *out_w = 0.0f;
        if (out_h) *out_h = 0.0f;
    }
}

// draw_text_px / measure_text_px: the default typeface's baked weights (ScriptFonts::text_font), as on Windows.
// Until the first atlas with it is built (the frame text first asks), PengVIn's text at the same size.
void VISE_CALL hud_draw_text_px(void* ctx, float x, float y, vise_str_view_t text,
                                float size_px, int32_t weight,
                                float r, float g, float b, float a, int32_t align)
{
    if (!std::isfinite(size_px) || size_px <= 0.0f || !text.data || text.len == 0u) return;
    auto* st = static_cast<HudDrawState*>(ctx);
    const std::string_view sv(text.data, text.len);
    if (ImFont* font = st ? g_overlay_ctx.fonts.text_font(size_px, weight, sv) : nullptr) {
        float draw_x = x;
        if (align == VISE_TEXT_ALIGN_CENTER || align == VISE_TEXT_ALIGN_RIGHT) {
            float w = 0.0f;
            vise::port::ScriptFonts::measure(font, size_px, sv, &w, nullptr);
            draw_x -= align == VISE_TEXT_ALIGN_CENTER ? w * 0.5f : w;
        }
        // snap_to_pixel at pixel scale 1.
        if (g_overlay_ctx.fonts.draw(st->surface, font, size_px, std::round(draw_x), std::round(y), sv, r, g, b, a))
            return;
    }
    hud_draw_text(ctx, x, y, text, size_px / 18.0f, r, g, b, a, align);
}

void VISE_CALL hud_measure_text_px(void* ctx, vise_str_view_t text, float size_px,
                                   int32_t weight, float* out_w, float* out_h)
{
    if (!std::isfinite(size_px) || size_px <= 0.0f || !text.data || text.len == 0u) {
        if (out_w) *out_w = 0.0f;
        if (out_h) *out_h = 0.0f;
        return;
    }
    if (ImFont* font = ctx ? g_overlay_ctx.fonts.text_font(size_px, weight, std::string_view(text.data, text.len))
                           : nullptr) {
        vise::port::ScriptFonts::measure(font, size_px, std::string_view(text.data, text.len), out_w, out_h);
        return;
    }
    hud_measure_text(ctx, text, size_px / 18.0f, out_w, out_h);
}

void VISE_CALL hud_draw_rect_gradient(void* ctx, float x, float y, float w, float h,
                                      float r0, float g0, float b0, float a0,
                                      float r1, float g1, float b1, float a1,
                                      int32_t direction)
{
    auto* st = static_cast<HudDrawState*>(ctx);
    const auto* s = st ? st->surface : nullptr;
    if (!s || !std::isfinite(x) || !std::isfinite(y) || !std::isfinite(w) || !std::isfinite(h) ||
        w <= 0.0f || h <= 0.0f || !std::isfinite(x + w) || !std::isfinite(y + h)) {
        return;
    }
    const bool has_grad =
        s->size >= offsetof(pengvin_overlay_t, rect_gradient) + sizeof(s->rect_gradient) &&
        s->rect_gradient != nullptr;
    if (has_grad) {
        const float c0[4] = {r0, g0, b0, a0};
        const float c1[4] = {r1, g1, b1, a1};
        float corners[4][4];
        if (direction == VISE_GRADIENT_VERTICAL) {
            std::memcpy(corners[0], c0, sizeof(c0));
            std::memcpy(corners[1], c0, sizeof(c0));
            std::memcpy(corners[2], c1, sizeof(c1));
            std::memcpy(corners[3], c1, sizeof(c1));
        } else {
            std::memcpy(corners[0], c0, sizeof(c0));
            std::memcpy(corners[1], c1, sizeof(c1));
            std::memcpy(corners[2], c1, sizeof(c1));
            std::memcpy(corners[3], c0, sizeof(c0));
        }
        s->rect_gradient(s->ctx, x, y, w, h, corners);
    } else if (s->rect) {
        const bool flat = (r0 == r1 && g0 == g1 && b0 == b1 && a0 == a1);
        if (flat) {
            s->rect(s->ctx, x, y, w, h, r0, g0, b0, a0, 0.0f);
            return;
        }
        // Host without rect_gradient: solid bands on whole-pixel edges (see hud_gradient.hpp).
        const bool vertical = (direction == VISE_GRADIENT_VERTICAL);
        std::array<vise::port::GradientBand, 32> bands{};
        const int count = vise::port::gradient_bands(vertical ? y : x, vertical ? h : w, bands.data(),
                                                     static_cast<int>(bands.size()));
        for (int i = 0; i < count; ++i) {
            const auto& band = bands[static_cast<std::size_t>(i)];
            const float t = band.t;
            const float r = r0 + (r1 - r0) * t;
            const float g = g0 + (g1 - g0) * t;
            const float b = b0 + (b1 - b0) * t;
            const float a = a0 + (a1 - a0) * t;
            if (vertical)
                s->rect(s->ctx, x, band.start, w, band.end - band.start, r, g, b, a, 0.0f);
            else
                s->rect(s->ctx, band.start, y, band.end - band.start, h, r, g, b, a, 0.0f);
        }
    }
}

void VISE_CALL hud_push_clip_rect(void* ctx, float x, float y, float w, float h)
{
    auto* st = static_cast<HudDrawState*>(ctx);
    const auto* s = st ? st->surface : nullptr;
    if (!s || !s->push_clip)
        return;
    if (!std::isfinite(x) || !std::isfinite(y) || !std::isfinite(w) || !std::isfinite(h) ||
        w < 0.0f || h < 0.0f || !std::isfinite(x + w) || !std::isfinite(y + h)) {
        return;
    }
    s->push_clip(s->ctx, x, y, w, h);
    ++st->clip_depth;
}

void VISE_CALL hud_pop_clip_rect(void* ctx)
{
    auto* st = static_cast<HudDrawState*>(ctx);
    const auto* s = st ? st->surface : nullptr;
    if (!s || !s->pop_clip || st->clip_depth == 0u)
        return;
    --st->clip_depth;
    s->pop_clip(s->ctx);
}

uint32_t VISE_CALL hud_create_canvas(void* ctx, uint32_t width, uint32_t height)
{
    auto* st = static_cast<HudDrawState*>(ctx);
    const auto* s = st ? st->surface : nullptr;
    if (!s || !s->canvas_create)
        return 0u;
    return s->canvas_create(s->ctx, width, height);
}

int32_t VISE_CALL hud_update_canvas(void* ctx, uint32_t canvas_id,
                                    const uint8_t* rgba, size_t byte_len,
                                    uint32_t stride_bytes)
{
    auto* st = static_cast<HudDrawState*>(ctx);
    const auto* s = st ? st->surface : nullptr;
    if (!s || !s->canvas_update)
        return 0;
    return s->canvas_update(s->ctx, canvas_id, rgba, byte_len, stride_bytes) ? 1 : 0;
}

int32_t VISE_CALL hud_draw_canvas(void* ctx, uint32_t canvas_id,
                                  float x, float y, float w, float h,
                                  float r, float g, float b, float a)
{
    auto* st = static_cast<HudDrawState*>(ctx);
    const auto* s = st ? st->surface : nullptr;
    if (!s || !s->canvas_draw)
        return 0;
    return s->canvas_draw(s->ctx, canvas_id, x, y, w, h, r, g, b, a) ? 1 : 0;
}

void VISE_CALL hud_destroy_canvas(void* ctx, uint32_t canvas_id)
{
    auto* st = static_cast<HudDrawState*>(ctx);
    const auto* s = st && st->thread == std::this_thread::get_id() ? st->surface : nullptr;
    if (s && s->canvas_destroy)
        s->canvas_destroy(s->ctx, canvas_id);
    else if (!s)
        (void)release_canvas_off_frame(canvas_id);
}

uint64_t hud_scope_save(void* ctx) noexcept
{
    const auto* st = static_cast<const HudDrawState*>(ctx);
    return st ? st->clip_depth : 0u;
}

void hud_scope_restore(void* ctx, uint64_t saved_depth) noexcept
{
    auto* st = static_cast<HudDrawState*>(ctx);
    const auto* s = st ? st->surface : nullptr;
    while (st && st->clip_depth > saved_depth) {
        --st->clip_depth;
        if (s && s->pop_clip)
            s->pop_clip(s->ctx);
    }
}

// Luau UI bridge callbacks: they only act on the overlay's render thread inside a frame (frame_surface).
int VISE_CALL luau_begin_window(void* ctx, const char* title, float x, float y, float w, float h,
                                uint32_t flags)
{
    auto* o = static_cast<OverlayContext*>(ctx);
    if (!frame_surface(o)) return 0;
    return o->ui.begin_window(title, x, y, w, h, flags) ? 1 : 0;
}

void VISE_CALL luau_end_window(void* ctx)
{
    auto* o = static_cast<OverlayContext*>(ctx);
    if (frame_surface(o)) o->ui.end_window();
}

void VISE_CALL luau_text(void* ctx, const char* text)
{
    auto* o = static_cast<OverlayContext*>(ctx);
    if (frame_surface(o) && text) o->ui.text(text);
}

int VISE_CALL luau_button(void* ctx, const char* label)
{
    auto* o = static_cast<OverlayContext*>(ctx);
    if (!frame_surface(o)) return 0;
    return o->ui.button(label ? label : "") ? 1 : 0;
}

int VISE_CALL luau_checkbox(void* ctx, const char* label, int* in_out_checked)
{
    auto* o = static_cast<OverlayContext*>(ctx);
    if (!frame_surface(o) || !in_out_checked) return 0;
    bool checked = *in_out_checked != 0;
    const bool changed = o->ui.checkbox(label ? label : "", checked);
    *in_out_checked = checked ? 1 : 0;
    return changed ? 1 : 0;
}

int VISE_CALL luau_slider_float(void* ctx, const char* label, float* in_out_val, float min_v, float max_v)
{
    auto* o = static_cast<OverlayContext*>(ctx);
    if (!frame_surface(o) || !in_out_val) return 0;
    return o->ui.slider(label ? label : "", *in_out_val, min_v, max_v) ? 1 : 0;
}

int VISE_CALL luau_slider_int(void* ctx, const char* label, int* in_out_val, int min_v, int max_v)
{
    auto* o = static_cast<OverlayContext*>(ctx);
    if (!frame_surface(o) || !in_out_val) return 0;
    return o->ui.slider(label ? label : "", *in_out_val, min_v, max_v) ? 1 : 0;
}

void VISE_CALL luau_separator(void* ctx)
{
    auto* o = static_cast<OverlayContext*>(ctx);
    if (frame_surface(o)) o->ui.separator();
}

void VISE_CALL luau_same_line(void* ctx)
{
    auto* o = static_cast<OverlayContext*>(ctx);
    if (frame_surface(o)) o->ui.same_line();
}

void VISE_CALL luau_push_color(void* ctx, uint32_t target, float r, float g, float b, float a)
{
    auto* o = static_cast<OverlayContext*>(ctx);
    if (frame_surface(o)) o->ui.push_color(target, vise::port::UiColor{r, g, b, a});
}

void VISE_CALL luau_pop_color(void* ctx, int count)
{
    auto* o = static_cast<OverlayContext*>(ctx);
    if (frame_surface(o)) o->ui.pop_color(count);
}

// vise.ui.draw_* and the clip rect: like the Windows bridge (ImGui's foreground draw list), over every window, even
// when called inside one. `s` is null outside the overlay frame.
struct ForegroundDraw {
    OverlayContext* o;
    const pengvin_overlay_t* s;
    bool recorded; // in the overlay frame, not the HUD pass, which draws at once
    uint64_t prev = 0u;
    explicit ForegroundDraw(void* ctx)
        : o(static_cast<OverlayContext*>(ctx)), s(draw_surface(o)), recorded(s && s == o->surface)
    {
        if (recorded)
            prev = o->ui.begin_foreground();
    }
    ~ForegroundDraw()
    {
        if (recorded)
            o->ui.end_foreground(prev);
    }
    ForegroundDraw(const ForegroundDraw&) = delete;
    ForegroundDraw& operator=(const ForegroundDraw&) = delete;
};

void VISE_CALL luau_draw_rect(void* ctx, float x, float y, float w, float h,
                              float r, float g, float b, float a, float rounding)
{
    const ForegroundDraw fg(ctx);
    const auto* s = fg.s;
    if (s && s->rect)
        s->rect(s->ctx, x, y, w, h, r, g, b, a, rounding);
}

// Text in `font` (a script font), else in PengVIn's own font: ImDrawList::AddText with the current font.
void draw_script_text(OverlayContext* o, const pengvin_overlay_t* s, ImFont* font, float x, float y,
                      std::string_view text, float r, float g, float b, float a)
{
    if (font && o->fonts.draw(s, font, x, y, text, r, g, b, a))
        return;
    if (s->text)
        s->text(s->ctx, x, y, pv_utf8(text), 1.0f, r, g, b, a, 0);
}

void VISE_CALL luau_draw_text(void* ctx, float x, float y, const char* text,
                              float r, float g, float b, float a)
{
    const ForegroundDraw fg(ctx);
    const auto* s = fg.s;
    if (!s || !text || !*text)
        return;
    draw_script_text(fg.o, s, fg.o->fonts.current(), x, y, text, r, g, b, a);
}

void VISE_CALL luau_draw_line(void* ctx, float x1, float y1, float x2, float y2,
                              float r, float g, float b, float a, float thickness)
{
    const ForegroundDraw fg(ctx);
    const auto* s = fg.s;
    if (s && s->line)
        s->line(s->ctx, x1, y1, x2, y2, r, g, b, a, thickness);
}

// Plugins made for Windows look for VISE's scripts folder beside the vise_core.dll they find and put their pictures and
// fonts in it. That file is in VISE's data folder here (src/win_compat.rs). Empty without it.
std::filesystem::path companion_scripts_dir()
{
    if (g_data_dir.empty())
        return {};
    return std::filesystem::path(g_data_dir) / "scripts";
}

// The file a script names for draw_image / load_font: the Windows overlay's asset roots (scripts folder, then the
// packages root), see script_assets.hpp. After them the scripts folder that plugins find.
bool resolve_luau_asset(const char* path, std::filesystem::path& out)
{
    if (!path || !*path || g_scripts_dir.empty())
        return false;
    try {
        std::filesystem::path scripts;
        if (!vise::core::utf8_to_path(g_scripts_dir, scripts))
            return false;
        return vise::port::resolve_script_asset(
                   scripts, vise::mod_package::packages_root_for_scripts({}, g_scripts_dir), path, out) ||
               vise::port::resolve_script_asset(companion_scripts_dir(), {}, path, out);
    } catch (...) {
        out.clear();
        return false;
    }
}

std::string path_utf8(const std::filesystem::path& p)
{
    const std::u8string u8 = p.u8string();
    return std::string(reinterpret_cast<const char*>(u8.data()), u8.size());
}

int VISE_CALL luau_draw_image(void* ctx, const char* path, float x, float y, float w, float h,
                              float r, float g, float b, float a)
{
    const ForegroundDraw fg(ctx);
    const auto* s = fg.s;
    if (!s || !s->image || !vise::core::are_finite_floats({x, y, w, h, r, g, b, a}) || w <= 0.0f)
        return 0;
    std::filesystem::path target;
    if (!resolve_luau_asset(path, target) || !vise::port::script_image_file_ok(target))
        return 0;
    const std::string resolved = path_utf8(target);
    return s->image(s->ctx, pv_utf8(resolved), x, y, w, h, r, g, b, a) ? 1 : 0;
}

// Any thread: the handle comes now, the font with the next overlay frame (Dx12ImGuiOverlay::load_font).
uint32_t VISE_CALL luau_load_font(void* ctx, const char* path, float size_px)
{
    auto* o = static_cast<OverlayContext*>(ctx);
    if (!o)
        return 0u;
    std::filesystem::path target;
    if (!resolve_luau_asset(path, target) || !vise::port::script_font_file_ok(target))
        return 0u;
    return o->fonts.load_font(target, size_px);
}

int VISE_CALL luau_push_font(void* ctx, uint32_t font_id)
{
    auto* o = static_cast<OverlayContext*>(ctx);
    return (draw_surface(o) && o->fonts.push_font(font_id)) ? 1 : 0;
}

void VISE_CALL luau_pop_font(void* ctx)
{
    auto* o = static_cast<OverlayContext*>(ctx);
    if (draw_surface(o))
        o->fonts.pop_font();
}

// Dx12ImGuiOverlay::measure_text: font_id 0 measures in the current font; a handle without a font gives 0 x 0.
void VISE_CALL luau_measure_text(void* ctx, const char* text, uint32_t font_id, float* out_w, float* out_h)
{
    if (out_w) *out_w = 0.0f;
    if (out_h) *out_h = 0.0f;
    auto* o = static_cast<OverlayContext*>(ctx);
    const auto* s = draw_surface(o);
    if (!s || !text)
        return;
    ImFont* font = font_id != 0u ? o->fonts.find(font_id) : o->fonts.current();
    if (font_id != 0u && !font)
        return;
    if (font) {
        vise::port::ScriptFonts::measure(font, text, out_w, out_h);
    } else if (*text && s->measure) {
        s->measure(s->ctx, pv_utf8(text), 1.0f, out_w, out_h);
    }
}

// Dx12ImGuiOverlay::draw_text_ex: a handle without a font draws in the current font.
void VISE_CALL luau_draw_text_ex(void* ctx, float x, float y, const char* text,
                                 float r, float g, float b, float a, uint32_t font_id)
{
    const ForegroundDraw fg(ctx);
    const auto* s = fg.s;
    if (!s || !text || !*text || !vise::core::are_finite_floats({x, y, r, g, b, a}))
        return;
    ImFont* font = font_id != 0u ? fg.o->fonts.find(font_id) : nullptr;
    draw_script_text(fg.o, s, font ? font : fg.o->fonts.current(), x, y, text, r, g, b, a);
}

uint32_t VISE_CALL luau_create_canvas(void* ctx, uint32_t w, uint32_t h)
{
    const auto* s = draw_surface(static_cast<OverlayContext*>(ctx));
    if (!s || !s->canvas_create) return 0;
    return s->canvas_create(s->ctx, w, h);
}

int VISE_CALL luau_update_canvas(void* ctx, uint32_t id, const uint8_t* rgba, size_t len, uint32_t stride)
{
    const auto* s = draw_surface(static_cast<OverlayContext*>(ctx));
    if (!s || !s->canvas_update) return 0;
    return s->canvas_update(s->ctx, id, rgba, len, stride) ? 1 : 0;
}

int VISE_CALL luau_draw_canvas(void* ctx, uint32_t id, float x, float y, float w, float h,
                               float r, float g, float b, float a)
{
    const ForegroundDraw fg(ctx);
    const auto* s = fg.s;
    if (!s || !s->canvas_draw) return 0;
    return s->canvas_draw(s->ctx, id, x, y, w, h, r, g, b, a) ? 1 : 0;
}

void VISE_CALL luau_destroy_canvas(void* ctx, uint32_t id)
{
    const auto* s = draw_surface(static_cast<OverlayContext*>(ctx));
    if (s && s->canvas_destroy)
        s->canvas_destroy(s->ctx, id);
    else if (!s)
        (void)release_canvas_off_frame(id);
}

void VISE_CALL luau_get_viewport_size(void* ctx, float* out_w, float* out_h)
{
    const auto* s = draw_surface(static_cast<OverlayContext*>(ctx));
    if (s) {
        if (out_w) *out_w = s->width;
        if (out_h) *out_h = s->height;
    } else {
        if (out_w) *out_w = 1920.0f;
        if (out_h) *out_h = 1080.0f;
    }
}

void VISE_CALL luau_push_clip_rect(void* ctx, float x, float y, float w, float h)
{
    const ForegroundDraw fg(ctx);
    const auto* s = fg.s;
    if (s && s->push_clip) {
        s->push_clip(s->ctx, x, y, w, h);
        if (!fg.recorded && fg.o->hud_clip_depth)
            ++*fg.o->hud_clip_depth;
    }
}

void VISE_CALL luau_pop_clip_rect(void* ctx)
{
    const ForegroundDraw fg(ctx);
    const auto* s = fg.s;
    if (!s || !s->pop_clip)
        return;
    if (!fg.recorded && fg.o->hud_clip_depth) {
        if (*fg.o->hud_clip_depth == 0u)
            return;
        --*fg.o->hud_clip_depth;
    }
    s->pop_clip(s->ctx);
}

void VISE_CALL luau_draw_rect_outline(void* ctx, float x, float y, float w, float h,
                                      float r, float g, float b, float a,
                                      float rounding, float thickness)
{
    const ForegroundDraw fg(ctx);
    const auto* s = fg.s;
    if (s && s->outline)
        s->outline(s->ctx, x, y, w, h, r, g, b, a, rounding, thickness);
}

// Dx12ImGuiOverlay::draw_game_atlas. The atlas was put on its canvas at the start of the frame
// (upload_game_atlas); until the game stored one, or when that upload failed, nothing is drawn.
int VISE_CALL luau_draw_game_atlas(void* ctx, float x, float y, float w, float h,
                                   float u0, float v0, float u1, float v1,
                                   float r, float g, float b, float a)
{
    const ForegroundDraw fg(ctx);
    const pengvin_overlay_t* s = fg.s;
    if (!s || !vise::core::are_finite_floats({x, y, w, h, u0, v0, u1, v1, r, g, b, a}) ||
        w <= 0.0f || h <= 0.0f || u0 == u1 || v0 == v1 ||
        u0 < 0.0f || u0 > 1.0f || u1 < 0.0f || u1 > 1.0f || v0 < 0.0f || v0 > 1.0f || v1 < 0.0f || v1 > 1.0f) {
        return 0;
    }
    const uint32_t canvas_id = g_game_atlas_overlay.canvas_id;
    if (canvas_id == 0u)
        return 0;

    const bool has_mesh =
        s->size >= offsetof(pengvin_overlay_t, draw_mesh) + sizeof(s->draw_mesh) &&
        s->draw_mesh != nullptr;
    if (has_mesh) {
        const pengvin_mesh_vertex_t verts[4] = {
            {x,     y,     u0, v0, r, g, b, a},
            {x + w, y,     u1, v0, r, g, b, a},
            {x + w, y + h, u1, v1, r, g, b, a},
            {x,     y + h, u0, v1, r, g, b, a},
        };
        const uint32_t indices[6] = {0u, 1u, 2u, 0u, 2u, 3u};
        s->draw_mesh(s->ctx, canvas_id, verts, 4u, indices, 6u);
        return 1;
    }

    if (s->canvas_draw && s->push_clip && s->pop_clip && u1 > u0 && v1 > v0) {
        const float full_w = w / (u1 - u0);
        const float full_h = h / (v1 - v0);
        const float draw_x = x - u0 * full_w;
        const float draw_y = y - v0 * full_h;
        s->push_clip(s->ctx, x, y, w, h);
        const int32_t ok = s->canvas_draw(s->ctx, canvas_id, draw_x, draw_y, full_w, full_h, r, g, b, a);
        s->pop_clip(s->ctx);
        return ok != 0 ? 1 : 0;
    }
    return 0;
}

// vise.ui.draw_rect_gradient / draw_text_px / measure_text_px (Dx12ImGuiOverlay's bridge_* in 0.9.7): the same
// pixels as the draw API's draw_rect_gradient / draw_text_px / measure_text_px, on the foreground like the other
// vise.ui.draw_* calls. Text is read up to its NUL, at most 4096 bytes, as upstream's cstr_view.
vise_str_view_t luau_cstr_view(const char* text) noexcept
{
    vise_str_view_t view{};
    view.data = text;
    view.len = text ? ::strnlen(text, 4096u) : 0u;
    return view;
}

void VISE_CALL luau_draw_rect_gradient(void* ctx, float x, float y, float w, float h,
                                       float r0, float g0, float b0, float a0,
                                       float r1, float g1, float b1, float a1, int32_t direction)
{
    const ForegroundDraw fg(ctx);
    if (!fg.s)
        return;
    HudDrawState state{fg.s};
    hud_draw_rect_gradient(&state, x, y, w, h, r0, g0, b0, a0, r1, g1, b1, a1, direction);
}

void VISE_CALL luau_draw_text_px(void* ctx, float x, float y, const char* text, float size_px, int32_t weight,
                                 float r, float g, float b, float a, int32_t align)
{
    const ForegroundDraw fg(ctx);
    if (!fg.s)
        return;
    HudDrawState state{fg.s};
    hud_draw_text_px(&state, x, y, luau_cstr_view(text), size_px, weight, r, g, b, a, align);
}

// Upstream measures whenever its ImGui context exists, in or out of a frame: the baked weights do not need one,
// PengVIn's own text (before the first atlas with the weight is built) does.
void VISE_CALL luau_measure_text_px(void* ctx, const char* text, float size_px, int32_t weight,
                                    float* out_w, float* out_h)
{
    HudDrawState state{draw_surface(static_cast<OverlayContext*>(ctx))};
    hud_measure_text_px(&state, luau_cstr_view(text), size_px, weight, out_w, out_h);
}

const vise_luau_ui_bridge_v1 g_luau_ui_bridge = {
    sizeof(vise_luau_ui_bridge_v1),
    &g_overlay_ctx,
    luau_begin_window,
    luau_end_window,
    luau_text,
    luau_button,
    luau_checkbox,
    luau_slider_float,
    luau_slider_int,
    luau_separator,
    luau_same_line,
    luau_push_color,
    luau_pop_color,
    luau_draw_rect,
    luau_draw_text,
    luau_draw_line,
    luau_draw_image,
    luau_load_font,
    luau_push_font,
    luau_pop_font,
    luau_measure_text,
    luau_draw_text_ex,
    luau_create_canvas,
    luau_update_canvas,
    luau_draw_canvas,
    luau_destroy_canvas,
    luau_get_viewport_size,
    luau_push_clip_rect,
    luau_pop_clip_rect,
    luau_draw_rect_outline,
    luau_draw_game_atlas,
    luau_draw_rect_gradient,
    luau_draw_text_px,
    luau_measure_text_px,
};

// Call with g_dispatch_mutex held: a plugin's start also uses Core's lifecycle state.
void start_pending_children() noexcept
{
    std::scoped_lock lock(g_children_mutex);
    if (!g_core) return;
    struct InChildrenLock {
        InChildrenLock() noexcept { tls_in_children_lock = true; }
        ~InChildrenLock() { tls_in_children_lock = false; }
    } in_children_lock;
    for (auto& child : g_children) {
        if (child->started) continue;
        if (child->init_fn) {
            child->session = std::make_unique<vise::offline::Core::Plugin>(*g_core);
            const auto st = child->session->start(child->init_fn, child->shutdown_fn);
            child->started = true;
            if (st == VISE_OK) {
                g_loaded_plugins.fetch_add(1u, std::memory_order_relaxed);
                g_core->log(VISE_LOG_INFO, "VISE started native plugin: " + child->name);
            } else {
                g_failed_plugins.fetch_add(1u, std::memory_order_relaxed);
                g_core->log(VISE_LOG_WARN,
                            "VISE plugin '" + child->name + "' init failed: " + vise_status_name(st));
            }
        } else if (child->shvi_load_fn) {
            child->shvi_bridge = std::make_unique<vise::compat::ShviPluginBridge>(
                *g_core, child->name, child->plugin_dir, child->shvi_load_fn, child->shvi_unload_fn);
            child->session = std::make_unique<vise::offline::Core::Plugin>(*g_core);
            const auto st = child->shvi_bridge->start(*child->session);
            child->started = true;
            if (st == VISE_OK) {
                g_loaded_plugins.fetch_add(1u, std::memory_order_relaxed);
                g_core->log(VISE_LOG_INFO, "VISE started ScriptHook-VI plugin: " + child->name);
            } else {
                g_failed_plugins.fetch_add(1u, std::memory_order_relaxed);
                g_core->log(VISE_LOG_WARN,
                            "VISE ScriptHook-VI plugin '" + child->name + "' load failed: " +
                                vise_status_name(st));
                child->session.reset();
                child->shvi_bridge.reset();
            }
        }
    }
}

#include "title_regions.inc"
#include "native_plugins.inc"

#ifdef _WIN32
// Where the player's plugins are: the mods folder itself. Empty without a data folder.
std::filesystem::path drop_in_plugins_dir()
{
    if (g_data_dir.empty())
        return {};
    const std::filesystem::path data(g_data_dir);
    auto mods = vise::mod_package::wingvin_mods_folder(data);
    return mods.empty() ? data / g_core_config.plugins_dir : mods;
}
#endif

}  // namespace

extern "C" {

// pengvin_vise_decode_image / pengvin_vise_free_image live in src/image_decode.rs.

uint64_t pengvin_vise_title_tls_block() noexcept
{
    if (!g_host || !g_host->memory.title_tls_block)
        return 0u;
    return static_cast<uint64_t>(g_host->memory.title_tls_block());
}

const void* pengvin_vise_trampoline_for(const void* site) noexcept
{
    if (!g_host || !g_host->hooks.trampoline_for || !site)
        return nullptr;
    return reinterpret_cast<const void*>(
        g_host->hooks.trampoline_for(reinterpret_cast<uintptr_t>(site)));
}

// The title's code at `site` as it is now, for EntryHook to tell why PengVIn refused a hook there.
bool pengvin_vise_read_code(const void* site, uint8_t* out, size_t len) noexcept
{
    if (!g_host || !g_host->memory.read || !site || !out)
        return false;
    return g_host->memory.read(reinterpret_cast<uintptr_t>(site), out, len);
}

uint64_t pengvin_vise_title_base() noexcept
{
    return g_host ? g_host->title_base : 0u;
}

void pengvin_vise_set_console_capture(int32_t open) noexcept
{
    const bool now_open = open != 0;
    const bool was_open = g_console_capture.exchange(now_open, std::memory_order_acq_rel);
    // While typing, hold the host's input focus so other mods' key actions do not fire on letters.
    // Upstream has no such arbiter; vise_core_set_input_capture is the closest. Not getting focus
    // (another mod's UI has it) leaves the console open with the title's keyboard still blocked.
    if (now_open && !was_open) {
        if (g_host && g_host->input.focus)
            g_console_focus_held.store(g_host->input.focus(g_host->input.ctx, true),
                                       std::memory_order_release);
    } else if (!now_open && was_open) {
        if (g_console_focus_held.exchange(false, std::memory_order_acq_rel) && g_host &&
            g_host->input.focus)
            (void)g_host->input.focus(g_host->input.ctx, false);
    }
}

const char* pengvin_vise_data_dir() noexcept
{
    return g_data_dir.empty() ? nullptr : g_data_dir.c_str();
}

// The mod's install folder: the built-in console treats it as upstream's VISE root
// (<mod_dir>/plugins/vise-console.ini, <mod_dir>/profiles/*.json).
const char* pengvin_vise_mod_dir() noexcept
{
    return g_mod_dir.empty() ? nullptr : g_mod_dir.c_str();
}

// The MCP mod settings (lib.rs): "Enable MCP bridge", "MCP port" (an index into the presets),
// "Allow Luau eval" and "Screenshot backend". Any thread; the bridge's supervisor applies them.
void pengvin_vise_configure_devtools(bool enabled, uint32_t port_index, bool allow_eval,
                                     uint32_t screenshot_backend) noexcept
{
    vise::port::dev_bridge_configure(enabled, port_index, allow_eval, screenshot_backend);
}

// "Native console" mod setting: starts or stops the built-in vise-console plugin. Upstream ships it
// in plugins/.disabled, so it is off unless the player turns it on. Called from the host's config
// callback, which runs on the script tick thread.
void pengvin_vise_set_console_enabled(bool enabled) noexcept
{
    if (!g_core)
        return;
    std::scoped_lock dispatch_lock(g_dispatch_mutex);
    if (enabled == static_cast<bool>(g_console_plugin))
        return;
    if (!enabled) {
        g_console_plugin->stop(); // Its shutdown closes the console, which releases capture/focus.
        g_console_plugin.reset();
        pengvin_vise_set_console_capture(0);
        g_core->log(VISE_LOG_INFO, "VISE built-in console stopped");
        return;
    }
    pengvin_vise_set_console_capture(0);
    g_console_plugin = std::make_unique<vise::offline::Core::Plugin>(*g_core);
    const auto console_st = g_console_plugin->start(vise_console_plugin_init, vise_console_plugin_shutdown);
    if (console_st == VISE_OK) {
        g_core->log(VISE_LOG_INFO, "VISE built-in console (`) ready");
    } else {
        g_core->log(VISE_LOG_WARN,
                    std::string("VISE vise-console init returned: ") + vise_status_name(console_st));
        g_console_plugin.reset();
    }
}

// The title's text lookup (0x37580D0) is detoured by VISE, and PengVIn gives each function to one mod only, so a
// child plugin that needs it too (ExtendedShops: its tab, tile and NPC style names) cannot hook it. Instead VISE
// passes the lookups it does not answer to that plugin's detour, which calls the original:
// title -> VISE -> plugin -> original. Two steps, as with MinHook: the plugin first gets the original (before
// anything can call its detour), then swaps its detour in where VISE calls the original, and back on removal.
// One plugin at a time: while one is in the chain, another gets no original.
void* pengvin_vise_text_chain_original(uintptr_t site) noexcept
{
    if (!g_host || g_host->title_base == 0u || site != static_cast<uintptr_t>(g_host->title_base) + 0x37580D0u)
        return nullptr;
    void* const trampoline = g_text_lookup_trampoline.load(std::memory_order_acquire);
    if (vise::core::game_ui_text_original().load(std::memory_order_acquire) != trampoline)
        return nullptr;
    return trampoline;
}

bool pengvin_vise_text_chain_swap(uintptr_t site, void* expected, void* replacement) noexcept
{
    if (!g_host || g_host->title_base == 0u || site != static_cast<uintptr_t>(g_host->title_base) + 0x37580D0u ||
        !expected || !replacement)
        return false;
    // Only between VISE's trampoline and one plugin's detour, and only if the pointer is still the one the
    // caller saw.
    void* const trampoline = g_text_lookup_trampoline.load(std::memory_order_acquire);
    if (!trampoline || (expected != trampoline && replacement != trampoline))
        return false;
    return vise::core::game_ui_text_original().compare_exchange_strong(expected, replacement,
                                                                     std::memory_order_acq_rel);
}

const void* pengvin_vise_get_gameui_api_v1() noexcept
{
    return g_native_game_ui_api ? g_native_game_ui_api : g_game_ui_api;
}

// The ViceHook bridge's hold_saves and drop_saves, on core's one story save hold as upstream's
// vicehook_options gives them.
// The vise.ini Core read, or its first candidate when none was found (the menu's update reminder
// row writes the file Core reads).
const char* pengvin_vise_ini_path() noexcept
{
    static thread_local std::string path;
    try {
        if (!g_core_config_path.empty())
            path = g_core_config_path.string();
        else if (!g_scripts_dir.empty())
            path = (std::filesystem::path(g_scripts_dir).lexically_normal().parent_path() / "vise.ini").string();
        else
            path.clear();
    } catch (...) {
        path.clear();
    }
    return path.c_str();
}

// The ViceHook bridge's set_flow_running, as upstream's vicehook_options gives it: Story Flow's
// run toggle, now, on the script thread VISE's dispatch runs on.
int pengvin_vise_set_flow_running(int run) noexcept
{
    if (!g_story_flow || g_active_script_thread == 0u || g_in_story_tick)
        return 0;
    g_in_story_tick = true;
    const bool ok = g_story_flow->set_running_sync(g_active_script_thread, run != 0);
    g_in_story_tick = false;
    return ok ? 1 : 0;
}

uint32_t pengvin_vise_hold_story_saves(uint32_t ms) noexcept
{
    return g_story_save_hold.hold(ms);
}

void pengvin_vise_drop_story_saves(uint32_t bits) noexcept
{
    g_story_save_hold.drop(bits);
}

const void* pengvin_vise_get_tick_counter() noexcept
{
    return &g_tick_counter;
}

void pengvin_vise_register_vk_provider(uintptr_t fn_ptr) noexcept
{
    if (!fn_ptr)
        return;
    vise::luau::register_vk_override(reinterpret_cast<vise::luau::VkOverrideFn>(fn_ptr));
}

void pengvin_vise_toggle_overlay() noexcept
{
    const bool prev = g_overlay_open.load(std::memory_order_relaxed);
    const bool next = !prev;
    g_overlay_open.store(next, std::memory_order_release);
    if (g_core)
        g_core->set_menu_open(next);
    if (!next)
        set_ui_capture(false);
    log_msg(VISE_LOG_INFO, next ? "VISE overlay menu: open" : "VISE overlay menu: closed");
}

// vise_core_get_ui_bridge of core_runtime.h: the drawing functions a native plugin's settings tab uses. They draw
// only while the tab's callback runs.
int32_t pengvin_vise_get_ui_bridge(void* out, uint32_t size) noexcept
{
    if (!out || size < sizeof(uint32_t))
        return 0;
    const uint32_t copied = std::min<uint32_t>(size, sizeof(g_luau_ui_bridge));
    std::memcpy(out, &g_luau_ui_bridge, copied);
    std::memcpy(out, &copied, sizeof(copied));
    return 1;
}

void pengvin_vise_set_menu_open(int32_t open) noexcept
{
    if (g_core)
        g_core->set_menu_open(open != 0);
}

int32_t pengvin_vise_get_status(vise_core_status_info_t* out_status) noexcept
{
    if (!out_status || out_status->size < VISE_CORE_STATUS_INFO_V1_SIZE)
        return 0;
    vise_core_status_info_t info{};
    const uint32_t copied = std::min<uint32_t>(out_status->size, sizeof(info));
    info.size = copied;
    if (!g_core) {
        info.state = VISE_CORE_STOPPED;
    } else if (host_image_matched(g_host)) {
        info.state = VISE_CORE_ACTIVE;
    } else {
        info.state = VISE_CORE_WAITING_FOR_IMAGE;
    }
    info.loaded_plugins = g_loaded_plugins.load(std::memory_order_acquire) +
                          g_dir_loaded_plugins.load(std::memory_order_relaxed);
    info.failed_plugins = g_failed_plugins.load(std::memory_order_acquire) +
                          g_dir_failed_plugins.load(std::memory_order_relaxed);
    info.matched_image_base = host_image_matched(g_host) ? g_host->title_base : 0u;
    info.tick_count = g_tick_counter.load(std::memory_order_acquire);
    info.luau_watch_active = g_luau_watching.load(std::memory_order_acquire) ? 1u : 0u;
    std::memcpy(out_status, &info, copied);
    return 1;
}

// vise_core_reload_plugin and vise_core_get_reloadable_plugin_count (core_dll.cpp), exported from src/lib.rs.
int32_t pengvin_vise_reload_plugin(const char* name_or_path) noexcept
{
    try {
        return request_plugin_reload(name_or_path);
    } catch (...) {
        return 0;
    }
}

uint32_t pengvin_vise_get_reloadable_plugin_count() noexcept
{
    std::scoped_lock lock(g_plugin_reload_mutex);
    return g_plugin_reload_open ? g_reloadable_plugins.load(std::memory_order_relaxed) : 0u;
}

struct PengvinEarlyHookDesc {
    uint32_t size;
    uint32_t flags;
    uint64_t target_rva;
    void* detour;
    void** original;
    const uint8_t* expected;
    uint32_t expected_len;
    uint32_t reserved;
};
static_assert(sizeof(PengvinEarlyHookDesc) == sizeof(vise_hook_desc_v1));

vise::core::ModShopRegistry& modshop_registry() noexcept
{
    static auto* instance = new vise::core::ModShopRegistry();
    return *instance;
}

std::atomic<bool> g_modshop_labels_applied{false};
std::atomic<bool> g_v110_subsystems_active{false};

void log_vehicle_durability_fault(const char* stage, const void* target,
                                  const vise::core::FaultReport& report) noexcept
{
    try {
        char buf[256]{};
        std::snprintf(buf, sizeof(buf),
                      "vehicle durability (%s) faulted at %p (code 0x%08x); hook auto-disabled until restart",
                      stage ? stage : "unknown", target, report.exception_code);
        log_msg(VISE_LOG_WARN, buf);
    } catch (...) {
    }
}

void log_timecycle_fault(const char* stage, const void* target,
                         const vise::core::FaultReport& report) noexcept
{
    try {
        char buf[256]{};
        std::snprintf(buf, sizeof(buf),
                      "timecycle (%s) faulted at %p (code 0x%08x); atmosphere hook stays disarmed until restart",
                      stage ? stage : "unknown", target, report.exception_code);
        log_msg(VISE_LOG_WARN, buf);
    } catch (...) {
    }
}

struct EarlyHookSlot {
    uint32_t id = 0u;
    void* owner = nullptr;
    uint64_t rva = 0u;
    vise::core::EntryHook hook{};
};

class EarlyHookRegistry {
public:
    void set_image(uint64_t base, uint64_t size) noexcept
    {
        std::scoped_lock lock(mutex_);
        image_base_ = base;
        image_size_ = size;
    }

    void clear_and_remove_all() noexcept
    {
        std::size_t disarmed = 0u;
        {
            std::scoped_lock lock(mutex_);
            image_base_ = 0u;
            image_size_ = 0u;
            for (auto& slot : slots_) {
                if (!slot.hook.installed())
                    continue;
                if (!slot.hook.uninstall()) {
                    (void)slot.hook.disarm();
                    ++disarmed;
                }
                slot.id = 0u;
                slot.owner = nullptr;
                slot.rva = 0u;
            }
            active_count_ = 0u;
        }
        if (disarmed != 0u) {
            log_msg(VISE_LOG_WARN,
                    std::to_string(disarmed) + " early plugin hook(s) could not be removed on shutdown; disarmed");
        }
    }

    int register_hook(const PengvinEarlyHookDesc* desc, uint32_t* out_id) noexcept
    {
        if (out_id != nullptr)
            *out_id = 0u;
        if (desc == nullptr || out_id == nullptr)
            return VISE_ERR_INVALID_ARG;
        if (desc->size < sizeof(PengvinEarlyHookDesc) || desc->flags != 0u ||
            desc->reserved != 0u || desc->detour == nullptr) {
            return VISE_ERR_INVALID_ARG;
        }
        if (desc->expected_len > vise::core::EntryHook::max_expected)
            return VISE_ERR_INVALID_ARG;
        if (desc->expected_len > 0u && desc->expected == nullptr)
            return VISE_ERR_INVALID_ARG;
        if (!vise::core::EntryHook::supported())
            return VISE_ERR_NOT_SUPPORTED;
#ifdef _WIN32
        HMODULE mod = nullptr;
        void* owner = nullptr;
        if (::GetModuleHandleExW(GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_PIN,
                                 reinterpret_cast<LPCWSTR>(desc->detour), &mod) &&
            mod != nullptr) {
            owner = static_cast<void*>(mod);
        }
        if (owner == nullptr)
            return VISE_ERR_UNAVAILABLE;
#else
        Dl_info dli{};
        void* owner = (::dladdr(desc->detour, &dli) != 0 && dli.dli_fbase != nullptr) ? dli.dli_fbase : nullptr;
        if (owner == nullptr)
            return VISE_ERR_UNAVAILABLE;
        // Pin the owning plugin DSO with RTLD_NODELETE so hot reload cannot unmap detour code
        // while an early hook is registered (upstream pins early-started modules via GetModuleHandleEx).
        if (dli.dli_fname != nullptr && dli.dli_fname[0] != '\0') {
            if (void* pinned = ::dlopen(dli.dli_fname, RTLD_NOW | RTLD_NOLOAD | RTLD_NODELETE))
                ::dlclose(pinned);
        }
#endif

        const std::size_t core_hook_count = g_core ? g_core->hook_count() : 0u;
        vise::core::EntryHookResult result = vise::core::EntryHookResult::ok;
        const char* reason = nullptr;
        bool out_of_slots = false;
        {
            std::scoped_lock lock(mutex_);
            if (image_base_ == 0u || image_size_ < vise::core::EntryPlan::patch_len)
                return VISE_ERR_NOT_SUPPORTED;
            if (desc->target_rva >= image_size_ ||
                image_size_ - desc->target_rva < vise::core::EntryPlan::patch_len) {
                return VISE_ERR_INVALID_ARG;
            }
            EarlyHookSlot* available = nullptr;
            for (auto& slot : slots_) {
                if (slot.hook.installed() && slot.rva == desc->target_rva) {
                    if (slot.owner != nullptr || !slot.hook.uninstall())
                        return VISE_ERR_ALREADY_REGISTERED;
                    slot.id = 0u;
                    slot.rva = 0u;
                }
                if (available == nullptr && !slot.hook.installed())
                    available = &slot;
            }
            if (available == nullptr ||
                active_count_ + core_hook_count >= vise::offline::Core::hook_capacity) {
                out_of_slots = true;
            } else {
                void* const target = reinterpret_cast<void*>(
                    static_cast<std::uintptr_t>(image_base_ + desc->target_rva));
                result = available->hook.install(
                    target, desc->detour, {desc->expected, desc->expected_len},
                    desc->original, &reason);
                if (result == vise::core::EntryHookResult::ok) {
                    uint32_t id = next_id_++;
                    if (id == 0u)
                        id = next_id_++;
                    available->id = id;
                    available->owner = owner;
                    available->rva = desc->target_rva;
                    ++active_count_;
                    *out_id = id;
                }
            }
        }
        if (out_of_slots) {
            log_msg(VISE_LOG_WARN, "early hook refused: hook capacity reached");
            return VISE_ERR_OUT_OF_MEMORY;
        }
        if (reason != nullptr) {
            char msg[224]{};
            std::snprintf(msg, sizeof(msg), "early hook at image+0x%llx %s: %s",
                          static_cast<unsigned long long>(desc->target_rva),
                          result == vise::core::EntryHookResult::ok ? "installed, but" : "refused",
                          reason);
            log_msg(VISE_LOG_WARN, msg);
        }
        switch (result) {
        case vise::core::EntryHookResult::ok:           return VISE_OK;
        case vise::core::EntryHookResult::bad_address:  return VISE_ERR_INVALID_ARG;
        case vise::core::EntryHookResult::bytes_differ: return VISE_ERR_NOT_FOUND;
        case vise::core::EntryHookResult::unsupported:  return VISE_ERR_NOT_SUPPORTED;
        case vise::core::EntryHookResult::no_memory:    return VISE_ERR_OUT_OF_MEMORY;
        case vise::core::EntryHookResult::busy:         return VISE_ERR_UNAVAILABLE;
        }
        return VISE_ERR_INTERNAL;
    }

    int unregister_hook(uint32_t id) noexcept
    {
        if (id == 0u)
            return VISE_ERR_NOT_FOUND;
        std::scoped_lock lock(mutex_);
        for (auto& slot : slots_) {
            if (!slot.hook.installed() || slot.id != id)
                continue;
            if (!slot.hook.uninstall())
                return VISE_ERR_UNAVAILABLE;
            slot.id = 0u;
            slot.owner = nullptr;
            slot.rva = 0u;
            if (active_count_ > 0u)
                --active_count_;
            return VISE_OK;
        }
        return VISE_ERR_NOT_FOUND;
    }

private:
    std::mutex mutex_{};
    std::array<EarlyHookSlot, vise::offline::Core::hook_capacity> slots_{};
    std::size_t active_count_ = 0u;
    uint32_t next_id_ = 1u;
    uint64_t image_base_ = 0u;
    uint64_t image_size_ = 0u;
};

EarlyHookRegistry g_early_hooks{};

int32_t pengvin_vise_get_gameui_api(void* out_api, uint32_t api_size) noexcept
{
    const vise_gameui_api_v1* api = g_native_game_ui_api ? g_native_game_ui_api : g_game_ui_api;
    if (!api || !out_api || api_size < sizeof(uint32_t))
        return 0;
    const uint32_t copied = std::min<uint32_t>(api_size, sizeof(vise_gameui_api_v1));
    std::memcpy(out_api, api, copied);
    std::memcpy(out_api, &copied, sizeof(copied));
    return 1;
}

int32_t pengvin_vise_get_story_script_api_v1(void* out_api, uint32_t api_size) noexcept
{
    return g_story_flow ? g_story_flow->copy_script_api(out_api, api_size) : 0;
}

int32_t pengvin_vise_get_modshop_api_v1(void* out_api, uint32_t api_size) noexcept
{
    if (out_api == nullptr || api_size < offsetof(vise_modshop_api_v1, ctx) + sizeof(void*))
        return 0;
    const vise_modshop_api_v1* const api = modshop_registry().api();
    if (api == nullptr || api->size == 0u || api->ctx == nullptr)
        return 0;
    const uint32_t copy_size = api_size < api->size ? api_size : api->size;
    std::memcpy(out_api, api, copy_size);
    std::memcpy(out_api, &copy_size, sizeof(copy_size));
    return 1;
}

int32_t pengvin_vise_get_vehicle_durability_api_v1(void* out_api, uint32_t api_size) noexcept
{
    return vise::core::vehicle_durability().copy_api(out_api, api_size);
}

int32_t pengvin_vise_get_timecycle_api_v1(void* out_api, uint32_t api_size) noexcept
{
    return vise::core::timecycle_manager().copy_api(out_api, api_size);
}

int32_t pengvin_vise_get_weapon_tuning_api_v1(void* out_api, uint32_t api_size) noexcept
{
    return vise::core::weapon_tuning().copy_api(out_api, api_size);
}

int32_t pengvin_vise_early_register_hook_v1(const void* desc, uint32_t* out_id) noexcept
{
    return g_early_hooks.register_hook(static_cast<const PengvinEarlyHookDesc*>(desc), out_id);
}

int32_t pengvin_vise_early_unregister_hook_v1(uint32_t id) noexcept
{
    return g_early_hooks.unregister_hook(id);
}

int32_t pengvin_vise_world_map_variant_v1(const void* sprite, uint32_t* key, const void** record) noexcept
{
    if (!g_game_ui)
        return VISE_ERR_UNAVAILABLE;
    return static_cast<int32_t>(vise::core::game_ui_map_variant(
        *g_game_ui, static_cast<const vise_gameui_map_sprite_v1*>(sprite), key, record));
}

int32_t pengvin_vise_get_native_tracer_bridge(void* out, uint32_t size) noexcept
{
    // As core_dll.cpp: the whole table or nothing.
    if (!out || size < sizeof(vise_native_tracer_api_v1))
        return 0;
    vise::core::NativeTracer* tracer = ensure_native_tracer();
    if (!tracer)
        return 0;
    const vise_native_tracer_api_v1 bridge = tracer->bridge();
    std::memcpy(out, &bridge, sizeof(bridge));
    return 1;
}

void pengvin_vise_set_input_capture(int32_t active) noexcept
{
    const bool on = active != 0;
    if (on) {
        // Baseline of faulted plugins at the moment of capture. A plugin may call this from its own init,
        // while start_pending_children holds g_children_mutex on this thread: then the next tick takes it.
        if (tls_in_children_lock) {
            g_capture_baseline_pending.store(true, std::memory_order_release);
        } else {
            std::scoped_lock lock(g_children_mutex);
            g_capture_fault_baseline = count_faulted_children_locked();
            g_capture_baseline_pending.store(false, std::memory_order_release);
        }
    }
    g_plugin_input_capture.store(on, std::memory_order_release);
}

// The sum of every mouse movement reported, for the menu's GetCursorPos deltas.
static std::atomic<int64_t> g_mouse_motion_x{0};
static std::atomic<int64_t> g_mouse_motion_y{0};

void pengvin_vise_mouse_motion(int64_t* x, int64_t* y) noexcept
{
    if (x)
        *x = g_mouse_motion_x.load(std::memory_order_acquire);
    if (y)
        *y = g_mouse_motion_y.load(std::memory_order_acquire);
}

// Tracked across all mouse reports so VISE Plugins / VISE Settings sees clicks even when VISE Menu is closed.
std::atomic<uint8_t> g_pause_mouse_buttons{0u};
std::atomic<bool> g_pause_overlay_alive{true};

// Every mouse report while the game has input. True takes it from the game.
bool pengvin_vise_on_mouse(uint8_t buttons, int32_t dx, int32_t dy, int32_t wheel) noexcept
{
    vise::port::qol_note_mouse(buttons, dx, dy, wheel); // the QoL worker's mouse activity
    if (dx != 0)
        g_mouse_motion_x.fetch_add(dx, std::memory_order_acq_rel);
    if (dy != 0)
        g_mouse_motion_y.fetch_add(dy, std::memory_order_acq_rel);
    const uint8_t pause_mask = static_cast<uint8_t>(buttons & 0x7u);
    const uint8_t pause_prev = g_pause_mouse_buttons.exchange(pause_mask, std::memory_order_acq_rel);
    if (g_core && g_core->pause_plugins_open() && g_pause_overlay_alive.load(std::memory_order_acquire)) {
        if ((pause_mask & 1u) != 0u && (pause_prev & 1u) == 0u)
            (void)g_core->capture_pause_input(0x01u, true, 0);
        if ((pause_mask & 2u) != 0u && (pause_prev & 2u) == 0u)
            (void)g_core->capture_pause_input(0x02u, true, 0);
        if (wheel != 0) {
            const int pause_wheel = (std::abs(wheel) < 60) ? (wheel * 120) : wheel;
            (void)g_core->capture_pause_input(0u, false, pause_wheel);
        }
        return true;
    }
    const bool vicehook_ate = vise::port::vicehook::on_mouse(buttons, wheel);
    if (!g_ui_capture.load(std::memory_order_acquire))
        return vicehook_ate;
    const uint8_t mask = static_cast<uint8_t>(buttons & 0x7u);
    const uint8_t prev = g_mouse_buttons_down.exchange(mask, std::memory_order_acq_rel);
    const uint8_t newly_pressed = static_cast<uint8_t>(mask & ~prev);
    if (newly_pressed != 0u)
        g_mouse_buttons_pressed.fetch_or(newly_pressed, std::memory_order_acq_rel);
    const bool down = (mask & 1u) != 0u;
    if (down && !g_mouse_down.load(std::memory_order_acquire))
        g_mouse_pressed.store(true, std::memory_order_release);
    g_mouse_down.store(down, std::memory_order_release);
    if (wheel != 0)
        g_mouse_wheel.fetch_add(wheel, std::memory_order_acq_rel);
    return true;
}

// PengVIn's want-text is one switch; VISE Menu (1), plugin ImGui (2) and a script slider's text field (4)
// each hold a bit of it, and the host hears only when the union turns on or off.
void pengvin_vise_set_want_text(uint32_t owner_bit, bool want) noexcept
{
    const uint32_t prev = want ? g_want_text_mask.fetch_or(owner_bit, std::memory_order_acq_rel)
                               : g_want_text_mask.fetch_and(~owner_bit, std::memory_order_acq_rel);
    const uint32_t next = want ? (prev | owner_bit) : (prev & ~owner_bit);
    if ((prev != 0u) == (next != 0u))
        return;
    if (const pengvin_input_ext_api_t* t = host_text_input())
        t->set_want_text(t->ctx, next != 0u);
}

void pengvin_vise_emit_event(const char* name, const char* payload_json) noexcept
{
    if (!g_core || !name || !*name)
        return;
    (void)g_core->emit_event(name, payload_json ? payload_json : "", VISE_EVENT_EMIT_DEFERRED);
}

}  // extern "C"

namespace {

bool install_site_detour(uint64_t base, uint32_t rva, const uint8_t* expected, size_t expected_len,
                         void* detour, void** out_trampoline) noexcept
{
    void* const site = reinterpret_cast<void*>(static_cast<uintptr_t>(base + rva));
    return pengvin_vise_install_detour(site, expected, expected_len, detour, out_trampoline);
}

// A single call site: checked, given its stub, then staged (see call_site_hook.hpp for the limits).
vise_port::CallSiteError install_call_site_hook(uint64_t base, uint32_t rva,
                                                const std::array<uint8_t, 5>& expected, void* detour,
                                                std::atomic<void*>& out_original) noexcept
{
    if (!g_host)
        return vise_port::CallSiteError::host_api_missing;
    return vise_port::install_call_site(g_host->memory, g_host->hooks, base,
                                        vise_port::CallSiteSpec{rva, expected, detour, &out_original});
}

void remove_site_detour(void* site) noexcept
{
    (void)pengvin_vise_remove_detour(site);
}

bool pengvin_has_title_thread_tls() noexcept
{
    return g_host && g_host->memory.title_tls_block && g_host->memory.title_tls_block() != 0u;
}

template <typename T>
bool read_title_val(uintptr_t addr, T& out) noexcept
{
    if (!g_host || !g_host->memory.read || addr < 0x10000u)
        return false;
    return g_host->memory.read(addr, reinterpret_cast<uint8_t*>(&out), sizeof(T));
}

bool read_title_bytes(uintptr_t addr, void* dst, std::size_t len) noexcept
{
    if (!g_host || !g_host->memory.read || addr < 0x10000u)
        return false;
    return g_host->memory.read(addr, static_cast<uint8_t*>(dst), len);
}

// ---- Spawn task tokens and the ped collector (core_dll.cpp 0.9.7; logic in script_tasks.hpp) ----

namespace script_tasks = vise::port::script_tasks;

// Upstream's g_script_bridge for these: the image, the epoch and the dispatching thread's program scans.
script_tasks::Bridge g_task_bridge{};

// upstream query_spawn_region, on the host's VirtualQuery.
bool query_task_region(uintptr_t address, vise::core::ScriptMemoryRegion& region) noexcept
{
    const pengvin_host_api_t* const host = PENGVIN_VISE_HOST_WITH(regions);
    if (!host || !host->regions.query)
        return false;
    pengvin_memory_region_t info{};
    info.size = sizeof(info);
    constexpr uint32_t page_noaccess = 0x01u;
    constexpr uint32_t page_guard = 0x100u;
    constexpr uint32_t read_mask = 0x02u | 0x04u | 0x08u | 0x20u | 0x40u | 0x80u;
    constexpr uint32_t exec_mask = 0x10u | 0x20u | 0x40u | 0x80u;
    if (!host->regions.query(host->regions.ctx, address, &info) || info.state != PENGVIN_MEM_COMMIT ||
        (info.protect & (page_guard | page_noaccess)) != 0u || info.region_size > UINTPTR_MAX - info.base)
        return false;
    region = {info.base, static_cast<uintptr_t>(info.base + info.region_size), (info.protect & read_mask) != 0u,
              (info.protect & exec_mask) != 0u, info.allocation_base};
    return true;
}

const script_tasks::Memory& task_memory() noexcept
{
    static const script_tasks::Memory with_regions{
        [](uintptr_t a, void* out, std::size_t n) noexcept { return read_title_bytes(a, out, n); },
        &query_task_region,
        nullptr,
    };
    static const script_tasks::Memory without_regions{
        [](uintptr_t a, void* out, std::size_t n) noexcept { return read_title_bytes(a, out, n); },
        nullptr,
        [](uintptr_t a, std::size_t n) noexcept {
            return g_host && g_host->memory.is_readable && g_host->memory.is_readable(a, n);
        },
    };
    const pengvin_host_api_t* const host = PENGVIN_VISE_HOST_WITH(regions);
    return host && host->regions.query ? with_regions : without_regions;
}

script_tasks::SpawnMemoryState& spawn_memory() noexcept
{
    thread_local script_tasks::SpawnMemoryState state{};
    return script_tasks::sync(state, g_task_bridge);
}

uintptr_t title_tls_block_now() noexcept
{
    return g_host && g_host->memory.title_tls_block ? g_host->memory.title_tls_block() : 0u;
}

// A thread older than ViceHook.dll has not shown its title block in that DLL's slot yet (title_tls_slot.c).
void show_title_tls_to_plugins() noexcept
{
#ifdef _WIN32
    using Show = void (*)(void*);
    static const Show show = []() noexcept -> Show {
        const HMODULE module = GetModuleHandleW(L"ViceHook.dll");
        return module ? reinterpret_cast<Show>(reinterpret_cast<void*>(GetProcAddress(module, "pengvin_show_title_tls")))
                      : nullptr;
    }();
    if (const uintptr_t block = title_tls_block_now(); show && block != 0u)
        show(reinterpret_cast<void*>(block));
#endif
}

// The program `ctx`'s GetProgram returns: a title function, called under the fault guard.
uintptr_t call_get_program(uintptr_t get_program, uintptr_t ctx) noexcept
{
    struct GetProgCall {
        uintptr_t fn;
        uintptr_t ctx;
        uintptr_t program;
    } call{get_program, ctx, 0u};
    const auto rep = vise::core::invoke_guarded([](void* u) {
        auto& c = *static_cast<GetProgCall*>(u);
        c.program = reinterpret_cast<uintptr_t (VISE_OBJSPAWN_GAME_CALL *)(uintptr_t)>(c.fn)(c.ctx);
    }, &call);
    if (rep.faulted) {
        spawn_memory().regions.clear();
        return 0u;
    }
    return call.program;
}

// upstream find_script_task_token_impl: 0 ped, 1 object, 2 vehicle.
uint32_t find_script_task_token(std::size_t type) noexcept
{
    auto& state = spawn_memory();
    const auto& mem = task_memory();
    bool faulted = false;
    uintptr_t ctx = 0u;
    uintptr_t get_program = 0u;
    if (!script_tasks::program_getter(state, mem, title_tls_block_now(), g_active_script_thread, ctx, get_program,
                                      faulted))
        return 0u;
    const uintptr_t program = call_get_program(get_program, ctx);
    uintptr_t table = 0u;
    uint32_t count = 0u;
    if (!script_tasks::program_task_table(state, mem, program, table, count, faulted))
        return 0u;
    return script_tasks::task_token(g_task_bridge, state, mem, program, table, count, type,
                                    g_active_script_thread != 0u, std::chrono::steady_clock::now());
}

uint32_t pengvin_find_ped_task_token() noexcept
{
    return find_script_task_token(0u);
}

uint32_t pengvin_find_object_task_token() noexcept
{
    return find_script_task_token(1u);
}

uint32_t pengvin_find_vehicle_task_token() noexcept
{
    return find_script_task_token(2u);
}

uintptr_t pengvin_ped_collector() noexcept
{
    return script_tasks::collector(spawn_memory(), task_memory(), title_tls_block_now(), g_active_script_thread);
}

bool pengvin_ped_task_finished(uintptr_t owner, uint32_t handle) noexcept
{
    return script_tasks::task_finished(spawn_memory(), task_memory(), owner, handle);
}

bool pengvin_probe_async_entity_task(uintptr_t owner, uint32_t handle,
                                     vise::core::TrackedSpawnTaskProbe& out) noexcept
{
    out = {};
    auto& state = spawn_memory();
    const auto& mem = task_memory();
    const uintptr_t task = script_tasks::strong_target(state, mem, owner, handle);
    if (task < 0x10000u)
        return false;
    std::array<uint64_t, 8> q{};
    bool faulted = false;
    if (!script_tasks::read_field(state, mem, task, 0u, q, faulted)) {
        if (faulted)
            state.regions.clear();
        return false;
    }
    const uint32_t status = static_cast<uint32_t>((q[2] >> 16u) & 0xFFu);
    if (status < 5u)
        return true;
    out.finished = true;
    const uint64_t err = q[4];
    const uint64_t lo = q[5];
    const uint64_t hi = q[6];
    if (status == 5u && err == 0u && (lo != 0u || hi != 0u)) {
        out.succeeded = true;
        out.handle_lo = lo;
        out.handle_hi = hi;
    }
    return true;
}

bool pengvin_addr_in_image_bounds(uintptr_t addr) noexcept
{
    const uint64_t base = g_exec_check_image_base.load(std::memory_order_acquire);
    const uint32_t size = g_exec_check_image_size.load(std::memory_order_acquire);
    return base != 0u && size != 0u && addr >= base && (addr - base) < size;
}

// ViceHook 0.30.0 animScene strong reference pins (core_dll.cpp 0.9.8).
constexpr uintptr_t kSceneMethodsRva = 0x098C4848u;
std::array<vise::core::PedSpawnNative::Holder, 16> g_scene_pins{};
std::atomic<uint32_t> g_scene_releases{0u};
std::atomic<unsigned> g_scene_count{0u};

void collect_scene_pins() noexcept
{
    auto* const spawn = g_ped_spawn_native.get();
    if (!spawn || !g_scene_count.load(std::memory_order_acquire) || !g_active_script_thread)
        return;
    const uint32_t pending = spawn->stopping.load(std::memory_order_acquire)
                                 ? 0xFFFFu
                                 : g_scene_releases.load(std::memory_order_acquire);
    if (!pending)
        return;
    const uintptr_t owner = pengvin_ped_collector();
    if (!owner)
        return;
    for (std::size_t i = 0; i < g_scene_pins.size(); ++i) {
        auto& pin = g_scene_pins[i];
        const uint32_t bit = 1u << i;
        if (!(pending & bit) || pin.collector != owner)
            continue;
        struct UnpinCall {
            vise::core::PedSpawnNative* spawn;
            void* holder;
        } call{spawn, pin.words.data()};
        const auto report = vise::core::invoke_guarded(
            [](void* user) {
                auto& c = *static_cast<UnpinCall*>(user);
                c.spawn->unpin_task(c.holder, nullptr);
            },
            &call);
        if (report.faulted)
            spawn_memory().regions.clear();
        pin = {};
        g_scene_releases.fetch_and(~bit, std::memory_order_acq_rel);
        g_scene_count.fetch_sub(1u, std::memory_order_acq_rel);
    }
}

void VISE_CALL release_scene_pin(void*, uintptr_t lease) noexcept
{
    if (lease && lease <= g_scene_pins.size())
        g_scene_releases.fetch_or(1u << (lease - 1u), std::memory_order_acq_rel);
}

uintptr_t VISE_CALL scene_pin_target(void*, uintptr_t lease) noexcept
{
    if (!g_active_script_thread || !lease || lease > g_scene_pins.size())
        return 0u;
    const auto& pin = g_scene_pins[lease - 1u];
    if (!pin.collector || pin.collector != pengvin_ped_collector())
        return 0u;
    return script_tasks::strong_target(spawn_memory(), task_memory(), pin.collector, pin.words[0]);
}

int VISE_CALL pin_scene(void*, uintptr_t object, vise_vh_scene_v1* out) noexcept
{
    auto* const spawn = g_ped_spawn_native.get();
    if (!g_active_script_thread || !object || !out || !spawn || spawn->stopping.load(std::memory_order_acquire))
        return 0;
    collect_scene_pins();
    const uintptr_t owner = pengvin_ped_collector();
    if (!owner)
        return 0;
    auto& state = spawn_memory();
    const auto& mem = task_memory();
    bool faulted = false;
    uintptr_t ctx = 0u;
    uintptr_t get_program = 0u;
    if (!script_tasks::program_getter(state, mem, title_tls_block_now(), g_active_script_thread, ctx, get_program,
                                      faulted))
        return 0;
    const uintptr_t program = call_get_program(get_program, ctx);
    if (!program)
        return 0;
    const uintptr_t base = static_cast<uintptr_t>(g_task_bridge.image_base);
    uintptr_t methods = 0u;
    uint32_t method_count = 0u;
    if (!script_tasks::read_field(state, mem, base, kSceneMethodsRva, methods, faulted) || !methods ||
        !script_tasks::read_field(state, mem, base, kSceneMethodsRva - 8u, method_count, faulted) ||
        !method_count || method_count > 65536u)
        return 0;
    for (std::size_t i = 0; i < g_scene_pins.size(); ++i) {
        auto& pin = g_scene_pins[i];
        if (pin.collector)
            continue;
        struct PinCall {
            vise::core::PedSpawnNative* spawn;
            void* holder;
            uintptr_t object;
        } call{spawn, pin.words.data(), object};
        const auto report = vise::core::invoke_guarded(
            [](void* user) {
                auto& c = *static_cast<PinCall*>(user);
                c.spawn->pin_task(c.holder, reinterpret_cast<void*>(c.object));
            },
            &call);
        if (report.faulted)
            spawn_memory().regions.clear();
        if (!pin.words[0])
            return 0;
        pin.collector = owner;
        g_scene_count.fetch_add(1u, std::memory_order_acq_rel);
        if (report.faulted) {
            release_scene_pin(nullptr, i + 1u);
            return 0;
        }
        out->program = program;
        out->methods = methods;
        out->method_count = method_count;
        out->lease = i + 1u;
        return 1;
    }
    return 0;
}

// The script hook's scan of the dispatching thread's program (probe_script_thread_thunk and
// lookup_program_task_flags_locked), for a due tick, before VISE's own: a running VM (state 1 at +0x10)
// gets its program's task table scanned a slice at a time, so the spawn natives of this tick and the next
// find their tokens. Upstream uses the result to choose the script thread it ticks on; PengVIn chooses that
// thread itself, so only the scan is kept.
void warm_script_task_tokens(uintptr_t script_thread) noexcept
{
    if (script_thread == 0u ||
        (!g_ped_spawn_native && !g_object_spawn_native && !g_item_give_native && !g_tracked_spawn_native))
        return;
    auto& state = spawn_memory();
    const auto& mem = task_memory();
    bool faulted = false;
    uint8_t vm_state = 0u;
    uintptr_t ctx = 0u;
    uintptr_t get_program = 0u;
    if (!script_tasks::readable(state, mem, script_thread, 0x58u) ||
        !script_tasks::read_field(state, mem, script_thread, 0x10u, vm_state, faulted) || vm_state != 1u ||
        !script_tasks::program_getter(state, mem, title_tls_block_now(), script_thread, ctx, get_program, faulted))
        return;
    const uintptr_t program = call_get_program(get_program, ctx);
    uintptr_t table = 0u;
    uint32_t count = 0u;
    if (script_tasks::program_task_table(state, mem, program, table, count, faulted))
        (void)script_tasks::warm_program(g_task_bridge, state, mem, program, table, count,
                                         std::chrono::steady_clock::now());
}

// How many bytes from `address` on can be read, up to `max`. Through the host: process_vm_readv refuses the card
// driver's mappings, and the game's script heap is in one.
std::size_t readable_run_from(uint64_t address, std::size_t max) noexcept
{
    static const std::size_t page = [] {
#ifdef _WIN32
        SYSTEM_INFO si{};
        ::GetSystemInfo(&si);
        return si.dwPageSize > 0u ? static_cast<std::size_t>(si.dwPageSize) : std::size_t{4096u};
#else
        const long size = ::sysconf(_SC_PAGESIZE);
        return size > 0 ? static_cast<std::size_t>(size) : std::size_t{4096u};
#endif
    }();
    if (address < 0x10000u || max == 0u)
        return 0u;
    const uint64_t end = address > UINT64_MAX - max ? UINT64_MAX : address + max;
    uint64_t at = address;
    while (at < end) {
        uint8_t byte = 0u; // one of every page
        if (!read_title_val(static_cast<uintptr_t>(at), byte))
            return static_cast<std::size_t>(at - address);
        at += std::min<uint64_t>(page - at % page, end - at);
    }
    return static_cast<std::size_t>(end - address);
}

void log_native_fault(const char* name, const char* step, const vise::core::FaultReport& report) noexcept
{
    try {
        char buf[256]{};
        vise::core::format_fault_report_into(report, buf, sizeof(buf));
        log_msg(VISE_LOG_WARN, std::string(name) + ": game " + (step ? step : "call") + " faulted (" + buf +
                                   "); it is off until the game restarts");
    } catch (...) {
    }
}

// Runs in place of the game's timecycle update: the game's own first, then the values mods hold.
uint64_t VISE_GAME_CALL timecycle_update_detour(void* self) noexcept
{
    uint64_t result = 0u;
    if (auto* const original = reinterpret_cast<uint64_t(VISE_GAME_CALL*)(void*)>(
            __atomic_load_n(&g_timecycle_original, __ATOMIC_ACQUIRE)))
        result = original(self);
    if (auto* const native = g_timecycle_hooked.load(std::memory_order_acquire))
        vise::core::apply_timecycle_overrides(*native);
    return result;
}

// The natives whose game addresses come from code patterns in VISE's own build profile, as on Windows. Each is
// offered only when every pattern matched and every function it calls is in the game's code.
// Build 1.0.2.1 STREAMING::HAS_MODEL_LOADED RVA (verified in profiles/natives.1.0.2.1.json).
constexpr uint32_t kHasModelLoadedRva_1_0_2_1 = 0x044695E0u;

class ProfileNatives {
public:
    ProfileNatives(uint64_t base, uint32_t image_size) : base_(base), image_size_(image_size) {}

    void offer_all(bool stop_watchdog)
    {
        using namespace vise::core;
        const ProfileParseResult parsed = parse_profile_json(vise_profile_1_0_2_1);
        if (parsed.error != ProfileError::none) {
            log_msg(VISE_LOG_WARN, "VISE build profile not used: " + parsed.message);
            return;
        }
        const Profile& profile = parsed.profile;
        const std::span<const std::byte> image(
            reinterpret_cast<const std::byte*>(static_cast<uintptr_t>(base_)), image_size_);
        code_ = executable_code_ranges(image, image_size_);
        const LocatorImage locator_image{image, code_};

        // Every list searches the whole game code, so they run side by side to keep startup short.
        LocatorResult ped, hint, texts, collections, items, outfits, vehicle, timecycle, objective, watchdog;
        {
            std::vector<std::thread> workers;
            const auto find = [&](const std::vector<LocatorStep>* steps, LocatorResult& out) {
                if (!steps || steps->empty()) {
                    out.error = "the build profile has no patterns for it";
                    return;
                }
                const auto run = [steps, &locator_image, &out]() noexcept {
                    try {
                        out = locate_code(*steps, locator_image);
                    } catch (...) {
                        out = {};
                    }
                };
                try {
                    workers.emplace_back(run);
                } catch (...) {
                    run();
                }
            };
            const auto steps_of = [](const auto& hook) { return hook ? &hook->locate : nullptr; };
            workers.reserve(stop_watchdog ? 10u : 9u);
            find(&profile.ped_spawn, ped);
            find(steps_of(profile.hud_hint), hint);
            find(steps_of(profile.text_messages), texts);
            find(steps_of(profile.outfit_collections), collections);
            find(steps_of(profile.outfit_items), items);
            find(steps_of(profile.model_outfits), outfits);
            find(steps_of(profile.vehicle_create), vehicle);
            find(steps_of(profile.timecycle_vars), timecycle);
            find(steps_of(profile.objective_text), objective);
            if (stop_watchdog)
                find(steps_of(profile.game_watchdog), watchdog);
            for (auto& worker : workers)
                worker.join();
        }

        offer_spawns(ped);
        offer_vehicle(vehicle);
        offer_hint(hint);
        offer_text_message(texts);
        offer_outfit_collections(collections);
        offer_outfit_items(items);
        offer_model_outfits(outfits);
        if (profile.timecycle_vars)
            offer_timecycle(timecycle, *profile.timecycle_vars);
        offer_objective(objective);
        if (stop_watchdog)
            offer_game_watchdog(watchdog);
        offer_gps_route();
        offer_wardrobe();
        offer_tracked_spawn(ped);
        offer_vehicle_part_params();
        offer_vehicle_handling();
        offer_vehicle_cosmetics();
        offer_entity_pools();
        offer_weather_wind();
        offer_law();
        offer_doors();
    }

private:
    template <typename T>
    bool in_code(T address) const noexcept
    {
        const uint64_t at = reinterpret_cast<uintptr_t>(address);
        if (at < base_)
            return false;
        const uint64_t rva = at - base_;
        for (const auto& range : code_) {
            if (rva >= range.rva && rva - range.rva < range.size)
                return true;
        }
        return false;
    }

    template <typename... T>
    bool all_in_code(T... addresses) const noexcept
    {
        return (in_code(addresses) && ...);
    }

    bool is_data(const void* address) const noexcept
    {
        return !in_code(address) && readable_run_from(reinterpret_cast<uintptr_t>(address), 8u) == 8u;
    }

    void offer_game_watchdog(const vise::core::LocatorResult& located)
    {
        using namespace vise::core;
        auto refuse_wd = [](const std::string& reason) {
            log_msg(VISE_LOG_WARN, "stop_game_watchdog: the game's watchdog keeps running: " + reason);
        };
        if (!located.ok) {
            refuse_wd("its code pattern was not found (" + located.error + ")");
            return;
        }
        const auto rva = located.rva(game_watchdog_locate_step);
        if (!rva.has_value()) {
            refuse_wd("its code pattern has no step named 'quit_flag'");
            return;
        }
        if (*rva >= image_size_) {
            refuse_wd("its code pattern led outside the game");
            return;
        }
        auto* const flag = reinterpret_cast<uint8_t*>(static_cast<uintptr_t>(base_ + *rva));
        // Windows also asks VirtualQuery whether the page is writable; PengVIn has no host call for page
        // protection, so a byte outside the code is written under stop_game_watchdog's fault guard, which
        // turns an unwritable page into the "faulted" refusal below.
        if (in_code(flag)) {
            char hex[32]{};
            std::snprintf(hex, sizeof(hex), "0x%x", static_cast<unsigned>(*rva));
            refuse_wd(std::string("its code pattern led to rva=") + hex + ", which is not writable game data");
            return;
        }
        if (!stop_game_watchdog(flag)) {
            char hex[32]{};
            std::snprintf(hex, sizeof(hex), "0x%x", static_cast<unsigned>(*rva));
            refuse_wd(std::string("setting its flag at rva=") + hex + " faulted");
            return;
        }
        log_msg(VISE_LOG_INFO,
                "stop_game_watchdog: the game's watchdog thread was asked to stop; "
                "the game no longer ends itself after 30 s without progress, so a "
                "real hang lasts until the game is closed");
    }

    static void refuse(const char* name, const vise::core::LocatorResult& located)
    {
        log_msg(VISE_LOG_WARN, std::string(name) + " not offered: " +
                                   (located.error.empty() ? "its game addresses did not check out" : located.error));
    }

    static bool add(uint64_t hash, vise::core::NativeHandler handler, void* user, const char* name)
    {
        if (g_native_registry->register_native(hash, handler, user, name) != VISE_OK) {
            log_msg(VISE_LOG_WARN, std::string(name) + " not offered: it could not be registered");
            return false;
        }
        log_msg(VISE_LOG_INFO, std::string(name) + " ready");
        return true;
    }

    // VISE::_CREATE_PED and VISE::_GIVE_ITEM_TO_PED: both start a game task that stays pinned until it ends.
    void offer_spawns(const vise::core::LocatorResult& located)
    {
        using namespace vise::core;
        const uint64_t pin = base_ + 0x0381A110u;
        const uint64_t unpin = base_ + 0x0205D410u;
        // The helpers are checked for this build only.
        if (!located.ok || located.rva("pin_task") != 0x0381A110u || located.rva("unpin_task") != 0x0205D410u ||
            located.rva("release_handle") != 0x00C18C80u || !in_code(reinterpret_cast<void*>(pin)) ||
            !in_code(reinterpret_cast<void*>(unpin))) {
            refuse(ped_spawn_native_name, located);
            refuse(item_give_native_name, located);
            return;
        }
        g_ped_spawn_native = std::make_unique<PedSpawnNative>();
        auto& ped = *g_ped_spawn_native;
        ped.game.create_ped = reinterpret_cast<void*>(base_ + 0x04BC8DC0u);
        ped.game.request_model = reinterpret_cast<void*>(base_ + 0x04461060u);
        ped.game.has_model_loaded = in_code(base_ + kHasModelLoadedRva_1_0_2_1)
                                        ? reinterpret_cast<void*>(static_cast<uintptr_t>(base_ + kHasModelLoadedRva_1_0_2_1))
                                        : nullptr;
        if (g_object_spawn_native && in_code(base_ + kHasModelLoadedRva_1_0_2_1)) {
            g_object_spawn_native->game.has_model_loaded =
                reinterpret_cast<void*>(static_cast<uintptr_t>(base_ + kHasModelLoadedRva_1_0_2_1));
        }
        ped.natives = g_native_registry.get();
        ped.find_ped_task_token = &pengvin_find_ped_task_token;
        ped.thread_ready = &has_valid_title_thread;
        ped.pin_task = reinterpret_cast<decltype(ped.pin_task)>(pin);
        ped.unpin_task = reinterpret_cast<decltype(ped.unpin_task)>(unpin);
        ped.collector = &pengvin_ped_collector;
        ped.finished = &pengvin_ped_task_finished;
        ped.on_fault = [](const char* step, const void*, const FaultReport& report) noexcept {
            log_native_fault(ped_spawn_native_name, step, report);
        };
        if (!all_in_code(ped.game.create_ped, ped.game.request_model)) {
            refuse(ped_spawn_native_name, located);
            g_ped_spawn_native.reset();
        } else if (!add(ped_spawn_native_hash, &ped_spawn_native, &ped, ped_spawn_native_name)) {
            g_ped_spawn_native.reset();
        } else {
            (void)register_ped_spawn_poll(*g_native_registry, ped);
        }

        g_item_give_native = std::make_unique<ItemGiveNative>();
        auto& give = *g_item_give_native;
        give.natives = g_native_registry.get();
        give.find_vehicle_task_token = &pengvin_find_vehicle_task_token;
        give.thread_ready = &has_valid_title_thread;
        give.pin_task = reinterpret_cast<decltype(give.pin_task)>(pin);
        give.unpin_task = reinterpret_cast<decltype(give.unpin_task)>(unpin);
        give.collector = &pengvin_ped_collector;
        give.finished = &pengvin_ped_task_finished;
        give.on_fault = [](const char* step, const void*, const FaultReport& report) noexcept {
            log_native_fault(item_give_native_name, step, report);
        };
        if (!add(item_give_native_hash, &item_give_native, &give, item_give_native_name))
            g_item_give_native.reset();
    }

    void offer_vehicle(const vise::core::LocatorResult& located)
    {
        using namespace vise::core;
        auto native = std::make_unique<VehicleCreateNative>();
        VehicleCreateHook hook{};
        if (!located.ok || !vehicle_create_from_located(located, hook) ||
            !resolve_vehicle_create(hook, base_, image_size_, native->game) || !in_code(native->game.submit)) {
            refuse(vehicle_create_native_name, located);
            return;
        }
        native->thread_ready = &has_valid_title_thread;
        native->on_fault = [](const void*, const FaultReport& report) noexcept {
            log_native_fault(vehicle_create_native_name, "submit", report);
        };
        if (add(vehicle_create_native_hash, &vehicle_create_native, native.get(), vehicle_create_native_name))
            g_vehicle_create_native = std::move(native);
    }

    void offer_hint(const vise::core::LocatorResult& located)
    {
        using namespace vise::core;
        auto native = std::make_unique<HudHintNative>();
        auto& game = native->game;
        HudHintHook hook{};
        if (!located.ok || !hud_hint_from_located(located, hook) ||
            !resolve_hud_hint(hook, base_, image_size_, game) ||
            !all_in_code(game.lock, game.unlock, game.message_manager, game.allocate, game.base_init, game.part_init,
                         game.set_string, game.post) ||
            !is_data(game.native_lock) || !is_data(game.vtable) || !is_data(game.vtable2)) {
            refuse(hud_hint_native_name, located);
            return;
        }
        native->thread_ready = &has_valid_title_thread;
        native->on_fault = [](const char* step, const void*, const FaultReport& report) noexcept {
            log_native_fault(hud_hint_native_name, step, report);
        };
        if (add(hud_hint_native_hash, &hud_hint_native, native.get(), hud_hint_native_name))
            g_hud_hint_native = std::move(native);
    }

    void offer_text_message(const vise::core::LocatorResult& located)
    {
        using namespace vise::core;
        auto native = std::make_unique<TextMessagesNative>();
        auto& game = native->game;
        TextMessagesHook hook{};
        if (!located.ok || !text_messages_from_located(located, hook) ||
            !resolve_text_messages(hook, base_, image_size_, game) ||
            !all_in_code(game.enter_heap, game.leave_heap, game.new_array, game.new_object, game.lock_heap,
                         game.unlock_heap) ||
            !is_data(game.tables) || !is_data(game.array_type) || !is_data(game.heap_base) ||
            !is_data(game.young_base) || !is_data(game.card_table) || !is_data(game.heaps)) {
            refuse(text_message_add_native_name, located);
            return;
        }
        native->thread_ready = &has_valid_title_thread;
        native->readable_from = &readable_run_from;
        native->on_fault = [](const char* step, const void*, const FaultReport& report) noexcept {
            if (report.faulted) {
                log_native_fault(text_message_add_native_name, step, report);
                return;
            }
            log_msg(VISE_LOG_WARN, std::string(text_message_add_native_name) + ": game " + (step ? step : "call") +
                                       " did not return what was asked for; it is off until the game restarts");
        };
        if (add(text_message_add_native_hash, &text_message_add_native, native.get(), text_message_add_native_name))
            g_text_messages_native = std::move(native);
    }

    void offer_outfit_collections(const vise::core::LocatorResult& located)
    {
        using namespace vise::core;
        auto native = std::make_unique<OutfitCollectionsNative>();
        OutfitCollectionsHook hook{};
        if (!located.ok || !outfit_collections_from_located(located, hook) ||
            !resolve_outfit_collections(hook, base_, image_size_, native->game) || !in_code(native->game.request)) {
            refuse(outfit_collection_load_native_name, located);
            return;
        }
        native->thread_ready = &has_valid_title_thread;
        native->fault_latch = &g_outfit_collections_faulted;
        native->on_fault = [](const void*, const FaultReport& report) noexcept {
            log_native_fault(outfit_collection_load_native_name, "request", report);
        };
        if (add(outfit_collection_load_native_hash, &outfit_collection_load_native, native.get(),
                outfit_collection_load_native_name))
            g_outfit_collections_native = std::move(native);
    }

    void offer_outfit_items(const vise::core::LocatorResult& located)
    {
        using namespace vise::core;
        auto native = std::make_unique<OutfitItemsNative>();
        auto& game = native->game;
        OutfitItemsHook hook{};
        if (!located.ok || !outfit_items_from_located(located, hook) ||
            !resolve_outfit_items(hook, base_, image_size_, game) ||
            !all_in_code(game.enter, game.leave, game.record) || !is_data(game.lock)) {
            refuse(outfit_collection_item_native_name, located);
            return;
        }
        native->thread_ready = &has_valid_title_thread;
        native->fault_latch = &g_outfit_items_faulted;
        native->on_fault = [](const void*, const FaultReport& report) noexcept {
            log_native_fault(outfit_collection_item_native_name, "record", report);
        };
        if (add(outfit_collection_item_native_hash, &outfit_collection_item_native, native.get(),
                outfit_collection_item_native_name))
            g_outfit_items_native = std::move(native);
    }

    void offer_model_outfits(const vise::core::LocatorResult& located)
    {
        using namespace vise::core;
        auto native = std::make_unique<ModelOutfitsNative>();
        auto& game = native->game;
        ModelOutfitsHook hook{};
        if (!located.ok || !model_outfits_from_located(located, hook) ||
            !resolve_model_outfits(hook, base_, image_size_, game) ||
            !all_in_code(game.outfits, game.outfit_id, game.request)) {
            refuse(model_outfit_request_native_name, located);
            return;
        }
        native->thread_ready = &has_valid_title_thread;
        native->fault_latch = &g_model_outfits_faulted;
        native->on_fault = [](const void*, const FaultReport& report) noexcept {
            log_native_fault(model_outfit_request_native_name, "request", report);
        };
        if (add(model_outfit_request_native_hash, &model_outfit_request_native, native.get(),
                model_outfit_request_native_name))
            g_model_outfits_native = std::move(native);
    }

    // Set, clear and get come together or not at all: a script must be able to undo what it set.
    void offer_timecycle(const vise::core::LocatorResult& located, const vise::core::TimecycleVarsHook& from_profile)
    {
        using namespace vise::core;
        auto native = std::make_unique<TimecycleVarsNative>();
        TimecycleVarsHook hook{};
        if (!located.ok || !timecycle_vars_from_located(located, from_profile, hook) ||
            !resolve_timecycle_vars(hook, base_, image_size_, native->game) ||
            !in_code(reinterpret_cast<void*>(base_ + hook.update)) || !is_data(native->game.frame) ||
            !is_data(native->game.names)) {
            refuse(timecycle_var_set_native_name, located);
            return;
        }
        native->thread_ready = &has_valid_title_thread;
        native->fault_latch = &g_timecycle_faulted;
        native->on_fault = [](const void*, const FaultReport& report) noexcept {
            log_native_fault(timecycle_var_set_native_name, "name table", report);
        };
        if (!install_site_detour(base_, hook.update, hook.update_prologue.data(), hook.update_prologue.size(),
                                 reinterpret_cast<void*>(&timecycle_update_detour), &g_timecycle_original)) {
            log_msg(VISE_LOG_WARN, std::string(timecycle_var_set_native_name) +
                                       " not offered: the game's timecycle update could not be hooked");
            return;
        }
        g_timecycle_site = reinterpret_cast<void*>(base_ + hook.update);
        g_timecycle_native = native.release();
        g_timecycle_hooked.store(g_timecycle_native, std::memory_order_release);
        if (!add(timecycle_var_set_native_hash, &timecycle_var_set_native, g_timecycle_native,
                 timecycle_var_set_native_name) ||
            !add(timecycle_var_clear_native_hash, &timecycle_var_clear_native, g_timecycle_native,
                 timecycle_var_clear_native_name) ||
            !add(timecycle_var_get_native_hash, &timecycle_var_get_native, g_timecycle_native,
                 timecycle_var_get_native_name)) {
            remove_timecycle();
        }
    }

    void offer_objective(const vise::core::LocatorResult& located)
    {
        using namespace vise::core;
        auto native = std::make_unique<ObjectiveTextNative>();
        auto& game = native->game;
        ObjectiveTextHook hook{};
        if (!located.ok || !objective_text_from_located(located, hook) ||
            !resolve_objective_text(hook, base_, image_size_, game) ||
            !all_in_code(game.lock, game.unlock, game.manager, game.set_text, game.print, game.clear) ||
            !is_data(game.native_lock)) {
            refuse(objective_show_native_name, located);
            return;
        }
        native->thread_ready = &has_valid_title_thread;
        native->on_fault = [](const char* step, const void*, const FaultReport& report) noexcept {
            log_native_fault(objective_show_native_name, step, report);
        };
        if (!add(objective_show_native_hash, &objective_show_native, native.get(), objective_show_native_name))
            return;
        if (!add(objective_clear_native_hash, &objective_clear_native, native.get(), objective_clear_native_name)) {
            (void)g_native_registry->unregister_native(objective_show_native_hash);
            return;
        }
        g_objective_text_native = std::move(native);
    }

    void offer_gps_route()
    {
        using namespace vise::core;
        // It only calls two game natives, so it needs both and nothing else.
        if (!native_exists_cb(nullptr, gps_route_init_params_hash) || !native_exists_cb(nullptr, gps_route_start_hash)) {
            log_msg(VISE_LOG_WARN, std::string(gps_route_native_name) + " and " +
                                       gps_route_to_blip_native_name + " not offered: the game's route natives are missing");
            return;
        }
        g_gps_route_native = std::make_unique<GpsRouteNative>();
        g_gps_route_native->natives = g_native_registry.get();
        const bool ok_coord =
            add(gps_route_native_hash, &gps_route_native, g_gps_route_native.get(), gps_route_native_name);
        const bool ok_blip = add(gps_route_to_blip_native_hash, &gps_route_to_blip_native, g_gps_route_native.get(),
                                 gps_route_to_blip_native_name);
        if (!ok_coord && !ok_blip)
            g_gps_route_native.reset();
    }

    void offer_wardrobe()
    {
        using namespace vise::core;
        auto native = std::make_unique<ClothingInventoryNative>();
        if (const char* refused =
                resolve_clothing_inventory(static_cast<uintptr_t>(base_), image_size_, native->game)) {
            log_msg(VISE_LOG_WARN, std::string("VISE::_WARDROBE natives not offered: ") + refused);
            return;
        }
        native->thread_ready = &has_valid_title_thread;
        native->current_tick = []() noexcept -> uint64_t { return g_tick_counter.load(std::memory_order_relaxed); };
        native->log = [](bool warn, const char* line) {
            log_msg(warn ? VISE_LOG_WARN : VISE_LOG_INFO, line ? line : "");
        };
        native->on_fault = [](const char* step, const void*, const FaultReport& report) noexcept {
            log_native_fault("VISE::_WARDROBE", step, report);
        };
        g_clothing_native = std::move(native);
        if (register_clothing_inventory_natives(*g_native_registry, *g_clothing_native) != VISE_OK) {
            log_msg(VISE_LOG_WARN, "VISE::_WARDROBE natives not all registered");
            return;
        }
        log_msg(VISE_LOG_INFO, "VISE::_WARDROBE_ITEM_COUNT, _GET_ITEM, _HAS_ITEM and _ADD_ITEM ready");
    }

    void offer_tracked_spawn(const vise::core::LocatorResult& located)
    {
        using namespace vise::core;
        constexpr uint32_t kRequestModelRva = 0x04461060u;
        if (!located.ok || located.rva("pin_task") != 0x0381A110u ||
            located.rva("unpin_task") != 0x0205D410u || located.rva("release_handle") != 0x00C18C80u) {
            log_msg(VISE_LOG_WARN, "VISE::_CREATE_*_TRACKED not offered: task holder helpers did not match");
            return;
        }
        const uint64_t pin_task = base_ + *located.rva("pin_task");
        const uint64_t unpin_task = base_ + *located.rva("unpin_task");
        const uint64_t release_handle = base_ + *located.rva("release_handle");
        const uint64_t request_model = base_ + kRequestModelRva;
        const uint64_t has_model_loaded = base_ + kHasModelLoadedRva_1_0_2_1;
        if (!in_code(pin_task) || !in_code(unpin_task) || !in_code(release_handle) || !in_code(request_model)) {
            log_msg(VISE_LOG_WARN, "VISE::_CREATE_*_TRACKED not offered: helper not in executable code");
            return;
        }
        auto native = std::make_unique<TrackedSpawnNative>();
        native->request_model = reinterpret_cast<void*>(static_cast<uintptr_t>(request_model));
        native->has_model_loaded =
            in_code(has_model_loaded) ? reinterpret_cast<void*>(static_cast<uintptr_t>(has_model_loaded)) : nullptr;
        native->natives = g_native_registry.get();
        native->find_ped_task_token = &pengvin_find_ped_task_token;
        native->find_vehicle_task_token = &pengvin_find_vehicle_task_token;
        native->find_object_task_token = &pengvin_find_object_task_token;
        native->thread_ready = &has_valid_title_thread;
        native->pin_task = reinterpret_cast<decltype(native->pin_task)>(static_cast<uintptr_t>(pin_task));
        native->unpin_task = reinterpret_cast<decltype(native->unpin_task)>(static_cast<uintptr_t>(unpin_task));
        native->collector = &pengvin_ped_collector;
        native->probe_task = &pengvin_probe_async_entity_task;
        native->on_fault = [](const char* step, const void*, const FaultReport& report) noexcept {
            log_native_fault("VISE::_CREATE_*_TRACKED", step, report);
        };
        g_tracked_spawn_native = std::move(native);
        if (register_tracked_spawn_natives(*g_native_registry, *g_tracked_spawn_native) != VISE_OK) {
            log_msg(VISE_LOG_WARN, "VISE::_CREATE_*_TRACKED not offered: registration failed");
            return;
        }
        log_msg(VISE_LOG_INFO, "VISE::_CREATE_*_TRACKED / _CREATE_RESULT / _CREATE_RELEASE ready");
    }

    void offer_vehicle_part_params()
    {
        using namespace vise::core;
        const uint64_t resolve_addr = base_ + vehicle_part_resolve_rva;
        const uint64_t archetype_addr = base_ + vehicle_part_get_archetype_rva;
        if (!in_code(resolve_addr) || !in_code(archetype_addr) ||
            vehicle_param_map_count_rva + sizeof(uint32_t) > image_size_ ||
            vehicle_part_type_bool_rva + sizeof(uintptr_t) > image_size_) {
            log_msg(VISE_LOG_WARN, "VISE::_*_VEHICLE_PART_PARAM* not offered: addresses out of bounds");
            return;
        }
        uint8_t prologue[12]{};
        if (!default_vehicle_part_read(static_cast<uintptr_t>(resolve_addr), prologue, sizeof(prologue)) ||
            !vehicle_resolve_prologue_matches(prologue, sizeof(prologue))) {
            log_msg(VISE_LOG_WARN, "VISE::_*_VEHICLE_PART_PARAM* not offered: resolver prologue mismatch");
            return;
        }
        auto native = std::make_unique<VehiclePartParamsNative>();
        native->natives = g_native_registry.get();
        native->thread_ready = &has_valid_title_thread;
        native->resolve_vehicle = reinterpret_cast<decltype(native->resolve_vehicle)>(static_cast<uintptr_t>(resolve_addr));
        native->get_archetype = reinterpret_cast<decltype(native->get_archetype)>(static_cast<uintptr_t>(archetype_addr));
        native->param_map_buckets_addr = static_cast<uintptr_t>(base_ + vehicle_param_map_buckets_rva);
        native->param_map_count_addr = static_cast<uintptr_t>(base_ + vehicle_param_map_count_rva);
        native->type_obj_bool_addr = static_cast<uintptr_t>(base_ + vehicle_part_type_bool_rva);
        native->type_obj_f32_addr = static_cast<uintptr_t>(base_ + vehicle_part_type_f32_rva);
        native->type_obj_int_addr = static_cast<uintptr_t>(base_ + vehicle_part_type_int_rva);
        native->on_fault = [](const char* step, const void*, const FaultReport& report) noexcept {
            log_native_fault("VISE::_*_VEHICLE_PART_PARAM*", step, report);
        };
        native->disabled.store(false, std::memory_order_release);
        g_vehicle_part_params_native = std::move(native);
        if (register_vehicle_part_param_natives(*g_native_registry, *g_vehicle_part_params_native) != VISE_OK) {
            log_msg(VISE_LOG_WARN, "VISE::_*_VEHICLE_PART_PARAM* not offered: registration failed");
            return;
        }
        log_msg(VISE_LOG_INFO, "VISE::_*_VEHICLE_PART_PARAM* / _GET_VEHICLE_PART_* / _GET_VEHICLE_PARAM_* ready");
    }

    void offer_vehicle_handling()
    {
        using namespace vise::core;
        if (image_size_ < kGameImageSize_1_0_2_1)
            return;
        const uint64_t resolve_addr = base_ + vehicle_handling_resolve_rva;
        const uint64_t c1e_addr = base_ + vehicle_ecs_c1e_getter_rva;
        if (!in_code(resolve_addr) || !in_code(c1e_addr) ||
            vehicle_ecs_components_per_entity_rva + sizeof(uint32_t) > image_size_ ||
            vehicle_ecs_index_table_rva + sizeof(uintptr_t) > image_size_ ||
            vehicle_ecs_pools_rva + sizeof(uintptr_t) > image_size_ ||
            kItemDatabaseBaseRva + sizeof(uintptr_t) > image_size_ ||
            kModKitCatalogRva + sizeof(uintptr_t) > image_size_) {
            log_msg(VISE_LOG_WARN, "VISE::_*_VEHICLE_HANDLING* not offered: addresses out of bounds");
            return;
        }
        uint8_t resolve_sig[12]{};
        uint8_t c1e_sig[16]{};
        if (!default_vehicle_handling_read(static_cast<uintptr_t>(resolve_addr), resolve_sig, sizeof(resolve_sig)) ||
            !vehicle_handling_resolve_prologue_matches(resolve_sig, sizeof(resolve_sig)) ||
            !default_vehicle_handling_read(static_cast<uintptr_t>(c1e_addr), c1e_sig, sizeof(c1e_sig)) ||
            !vehicle_ecs_c1e_prologue_matches(c1e_sig, sizeof(c1e_sig))) {
            log_msg(VISE_LOG_WARN, "VISE::_*_VEHICLE_HANDLING* not offered: prologue mismatch");
            return;
        }
        auto native = std::make_unique<VehicleHandlingNativesState>();
        native->natives = g_native_registry.get();
        native->thread_ready = &has_valid_title_thread;
        native->resolve_vehicle = reinterpret_cast<decltype(native->resolve_vehicle)>(static_cast<uintptr_t>(resolve_addr));
        native->ecs_components_per_entity_addr = static_cast<uintptr_t>(base_ + vehicle_ecs_components_per_entity_rva);
        native->ecs_index_table_addr = static_cast<uintptr_t>(base_ + vehicle_ecs_index_table_rva);
        native->ecs_pools_addr = static_cast<uintptr_t>(base_ + vehicle_ecs_pools_rva);
        native->image_base = reinterpret_cast<const void*>(static_cast<uintptr_t>(base_));
        native->image_size = image_size_;
        native->coff_timestamp = 0x6AF783D4u;
        native->on_fault = [](const char* step, const void*, const FaultReport& report) noexcept {
            log_native_fault("VISE::_*_VEHICLE_HANDLING*", step, report);
        };
        native->clear_overrides();
        native->disabled.store(false, std::memory_order_release);

        const uint64_t get_wheel_addr = base_ + vehicle_ecs_wheel_get_rva;
        const uint64_t set_height_addr = base_ + vehicle_wheel_height_set_rva;
        const uint64_t set_visual_addr = base_ + vehicle_wheel_visual_height_set_rva;
        uint8_t wheel_sig[12]{};
        uint8_t height_sig[10]{};
        uint8_t visual_sig[16]{};
        if (in_code(get_wheel_addr) && in_code(set_height_addr) && in_code(set_visual_addr) &&
            default_vehicle_handling_read(static_cast<uintptr_t>(get_wheel_addr), wheel_sig, sizeof(wheel_sig)) &&
            default_vehicle_handling_read(static_cast<uintptr_t>(set_height_addr), height_sig, sizeof(height_sig)) &&
            default_vehicle_handling_read(static_cast<uintptr_t>(set_visual_addr), visual_sig, sizeof(visual_sig)) &&
            vehicle_wheel_height_prologues_match(wheel_sig, sizeof(wheel_sig), height_sig, sizeof(height_sig),
                                                 visual_sig, sizeof(visual_sig))) {
            native->get_wheel = reinterpret_cast<decltype(native->get_wheel)>(static_cast<uintptr_t>(get_wheel_addr));
            native->set_wheel_runtime_height =
                reinterpret_cast<decltype(native->set_wheel_runtime_height)>(static_cast<uintptr_t>(set_height_addr));
            native->set_wheel_visual_height =
                reinterpret_cast<decltype(native->set_wheel_visual_height)>(static_cast<uintptr_t>(set_visual_addr));
        }
        g_vehicle_handling_native = std::move(native);
        if (register_vehicle_handling_natives(*g_native_registry, *g_vehicle_handling_native) != VISE_OK) {
            log_msg(VISE_LOG_WARN, "VISE::_*_VEHICLE_HANDLING* not offered: registration failed");
            return;
        }
        log_msg(VISE_LOG_INFO, "VISE::_*_VEHICLE_HANDLING* / _GET_VEHICLE_MOD_KIT_* ready");
    }

    void offer_vehicle_cosmetics()
    {
        using namespace vise::core;
        if (image_size_ < kGameImageSize_1_0_2_1)
            return;
        const uint64_t resolve_addr = base_ + vehicle_handling_resolve_rva;
        const uint64_t c1e_addr = base_ + vehicle_ecs_c1e_getter_rva;
        if (!in_code(resolve_addr) || !in_code(c1e_addr) ||
            vehicle_ecs_components_per_entity_rva + sizeof(uint32_t) > image_size_ ||
            vehicle_ecs_index_table_rva + sizeof(uintptr_t) > image_size_ ||
            vehicle_ecs_pools_rva + sizeof(uintptr_t) > image_size_ ||
            kItemDatabaseBaseRva + sizeof(uintptr_t) > image_size_ ||
            vehicle_paint_catalog_rva + sizeof(uintptr_t) > image_size_ ||
            vehicle_preset_catalog_rva + sizeof(uintptr_t) > image_size_ ||
            vehicle_light_group_count_rva + sizeof(uint32_t) > image_size_ ||
            vehicle_light_group_hashes_rva + sizeof(uintptr_t) > image_size_) {
            log_msg(VISE_LOG_WARN, "VISE::_*_VEHICLE_PLATE_TEXT / cosmetics not offered: addresses out of bounds");
            return;
        }
        uint8_t resolve_sig[12]{};
        uint8_t c1e_sig[16]{};
        if (!default_vehicle_handling_read(static_cast<uintptr_t>(resolve_addr), resolve_sig, sizeof(resolve_sig)) ||
            !vehicle_handling_resolve_prologue_matches(resolve_sig, sizeof(resolve_sig)) ||
            !default_vehicle_handling_read(static_cast<uintptr_t>(c1e_addr), c1e_sig, sizeof(c1e_sig)) ||
            !vehicle_ecs_c1e_prologue_matches(c1e_sig, sizeof(c1e_sig))) {
            log_msg(VISE_LOG_WARN, "VISE::_*_VEHICLE_PLATE_TEXT / cosmetics not offered: prologue mismatch");
            return;
        }
        auto native = std::make_unique<VehicleCosmeticsNativesState>();
        native->thread_ready = &has_valid_title_thread;
        native->resolve_vehicle = reinterpret_cast<decltype(native->resolve_vehicle)>(static_cast<uintptr_t>(resolve_addr));
        native->ecs_components_per_entity_addr = static_cast<uintptr_t>(base_ + vehicle_ecs_components_per_entity_rva);
        native->ecs_index_table_addr = static_cast<uintptr_t>(base_ + vehicle_ecs_index_table_rva);
        native->ecs_pools_addr = static_cast<uintptr_t>(base_ + vehicle_ecs_pools_rva);
        native->item_database_base_addr = static_cast<uintptr_t>(base_ + kItemDatabaseBaseRva);
        native->paint_catalog_ptr_addr = static_cast<uintptr_t>(base_ + vehicle_paint_catalog_rva);
        native->vehicle_preset_catalog_ptr_addr = static_cast<uintptr_t>(base_ + vehicle_preset_catalog_rva);
        native->light_group_count_addr = static_cast<uintptr_t>(base_ + vehicle_light_group_count_rva);
        native->light_group_hashes_ptr_addr = static_cast<uintptr_t>(base_ + vehicle_light_group_hashes_rva);
        native->on_fault = [](const char* step, const void*, const FaultReport& report) noexcept {
            log_native_fault("VISE::_*_VEHICLE_COSMETICS", step, report);
        };
        native->disabled.store(false, std::memory_order_release);

        const uint64_t c16_addr = base_ + vehicle_ecs_c16_getter_rva;
        const uint64_t get_plate_data_addr = base_ + vehicle_plate_data_getter_rva;
        const uint64_t set_plate_text_addr = base_ + vehicle_plate_set_text_rva;
        const uint64_t apply_plate_shader_addr = base_ + vehicle_plate_apply_shader_rva;
        const uint64_t get_plate_text_addr = base_ + vehicle_plate_get_text_rva;
        if (in_code(c16_addr) && in_code(get_plate_data_addr) && in_code(set_plate_text_addr) &&
            in_code(apply_plate_shader_addr)) {
            native->get_plate_data =
                reinterpret_cast<decltype(native->get_plate_data)>(static_cast<uintptr_t>(get_plate_data_addr));
            native->set_plate_text =
                reinterpret_cast<decltype(native->set_plate_text)>(static_cast<uintptr_t>(set_plate_text_addr));
            native->apply_plate_shader =
                reinterpret_cast<decltype(native->apply_plate_shader)>(static_cast<uintptr_t>(apply_plate_shader_addr));
            if (in_code(get_plate_text_addr)) {
                native->get_plate_text =
                    reinterpret_cast<decltype(native->get_plate_text)>(static_cast<uintptr_t>(get_plate_text_addr));
            }
        }
        g_vehicle_cosmetics_native = std::move(native);
        if (register_vehicle_cosmetics_natives(*g_native_registry, *g_vehicle_cosmetics_native) != VISE_OK) {
            log_msg(VISE_LOG_WARN, "VISE::_*_VEHICLE_PLATE_TEXT / cosmetics not offered: registration failed");
            return;
        }
        log_msg(VISE_LOG_INFO, "VISE::_*_VEHICLE_PLATE_TEXT / _GET_PAINT_* / _GET_VEHICLE_PRESET_* / _GET_VEHICLE_LIGHT_GROUP_* ready");
    }

    void offer_entity_pools()
    {
        using namespace vise::core;
        EntityPoolsGame game{};
        if (!resolve_entity_pools(base_, image_size_, game)) {
            log_msg(VISE_LOG_WARN, "VISE::_POOL_* not offered: image bounds do not cover entity pools");
            return;
        }
        if (!in_code(reinterpret_cast<uintptr_t>(game.entity_to_guid)) ||
            !in_code(reinterpret_cast<uintptr_t>(game.resolve_guid))) {
            log_msg(VISE_LOG_WARN, "VISE::_POOL_* not offered: entity GUID helper not in code");
            return;
        }
        g_exec_check_image_base.store(base_, std::memory_order_release);
        g_exec_check_image_size.store(image_size_, std::memory_order_release);
        auto native = std::make_unique<EntityPoolsNative>();
        native->game = game;
        native->thread_ready = &has_valid_title_thread;
        native->is_exec = &pengvin_addr_in_image_bounds;
        native->on_fault = [](const char* step, const void*, const FaultReport& report) noexcept {
            log_native_fault("VISE::_POOL_*", step, report);
        };
        native->disabled.store(false, std::memory_order_release);
        g_entity_pools_native = std::move(native);
        if (register_entity_pool_natives(*g_native_registry, *g_entity_pools_native) != VISE_OK) {
            log_msg(VISE_LOG_WARN, "VISE::_POOL_* not offered: registration failed");
            return;
        }
        log_msg(VISE_LOG_INFO, "VISE::_POOL_GET_CAPACITY / _POOL_GET_COUNT / _POOL_SNAPSHOT* / _POOL_FIND_NEAREST / _POOL_COUNT_IN_RADIUS ready");
    }

    void offer_weather_wind()
    {
        using namespace vise::core;
        WeatherWindGame game{};
        if (!resolve_weather_wind_game(base_, image_size_, game)) {
            log_msg(VISE_LOG_WARN, "VISE::_WEATHER_* / _WIND_* / _CLOCK_* not offered: image bounds too small");
            return;
        }
        auto native = std::make_unique<WeatherWindNativesState>();
        native->game = game;
        native->thread_ready = &has_valid_title_thread;
        native->on_fault = [](const char* step, const void*, const FaultReport& report) noexcept {
            log_native_fault("VISE::_WEATHER_*", step, report);
        };
        native->reset_tracking();
        native->disabled.store(false, std::memory_order_release);
        g_weather_wind_native = std::move(native);
        if (register_weather_wind_natives(*g_native_registry, *g_weather_wind_native) != VISE_OK) {
            log_msg(VISE_LOG_WARN, "VISE::_WEATHER_* / _WIND_* / _CLOCK_* not offered: registration failed");
            return;
        }
        log_msg(VISE_LOG_INFO, "VISE::_WEATHER_* / _WIND_*_DIRECTION_OVERRIDE / _CLOCK_*_MS_PER_MINUTE ready");
    }

    void offer_law()
    {
        using namespace vise::core;
        LawNativesGame game{};
        if (!resolve_law_natives(base_, image_size_, game)) {
            log_msg(VISE_LOG_WARN, "VISE::_LAW_* not offered: image bounds too small");
            return;
        }
        if (!in_code(reinterpret_cast<uintptr_t>(game.resolve_ped)) ||
            !in_code(reinterpret_cast<uintptr_t>(game.get_c4a)) ||
            !in_code(reinterpret_cast<uintptr_t>(game.resolve_incident))) {
            log_msg(VISE_LOG_WARN, "VISE::_LAW_* not offered: helper not in code");
            return;
        }
        auto native = std::make_unique<LawNativesState>();
        native->game = game;
        native->thread_ready = &has_valid_title_thread;
        native->on_fault = [](const char* step, const void*, const FaultReport& report) noexcept {
            log_native_fault("VISE::_LAW_*", step, report);
        };
        native->disabled.store(false, std::memory_order_release);
        g_law_natives_state = std::move(native);
        if (register_law_natives(*g_native_registry, *g_law_natives_state) != VISE_OK) {
            log_msg(VISE_LOG_WARN, "VISE::_LAW_* not offered: registration failed");
            return;
        }
        log_msg(VISE_LOG_INFO, "VISE::_LAW_GET_PED_STATE / _LAW_GET_PED_FLAGS / _LAW_SET_PED_FLAG / _LAW_GET_MAX_WANTED / _LAW_GET_THREAT_STATE / _LAW_GET_PED_INCIDENT_ID ready");
    }

    void offer_doors()
    {
        using namespace vise::core;
        DoorNativesGame game{};
        if (!resolve_door_natives(base_, image_size_, game)) {
            log_msg(VISE_LOG_WARN, "VISE::_DOOR_* not offered: image bounds too small");
            return;
        }
        g_exec_check_image_base.store(base_, std::memory_order_release);
        g_exec_check_image_size.store(image_size_, std::memory_order_release);
        auto native = std::make_unique<DoorNativesState>();
        native->game = game;
        native->thread_ready = &has_valid_title_thread;
        native->is_exec = &pengvin_addr_in_image_bounds;
        native->on_fault = [](const char* step, const void*, const FaultReport& report) noexcept {
            log_native_fault("VISE::_DOOR_*", step, report);
        };
        native->disabled.store(false, std::memory_order_release);
        g_door_natives_state = std::move(native);
        if (register_door_natives(*g_native_registry, *g_door_natives_state) != VISE_OK) {
            log_msg(VISE_LOG_WARN, "VISE::_DOOR_* not offered: registration failed");
            return;
        }
        log_msg(VISE_LOG_INFO, "VISE::_DOOR_GET_COUNT / _DOOR_SNAPSHOT* / _DOOR_GET_INFO / _DOOR_GET_POS / _DOOR_FIND_NEAREST ready");
    }

public:
    static void remove_timecycle() noexcept
    {
        using namespace vise::core;
        if (g_native_registry) {
            (void)g_native_registry->unregister_native(timecycle_var_set_native_hash);
            (void)g_native_registry->unregister_native(timecycle_var_clear_native_hash);
            (void)g_native_registry->unregister_native(timecycle_var_get_native_hash);
        }
        g_timecycle_hooked.store(nullptr, std::memory_order_release);
        if (g_timecycle_site)
            remove_site_detour(g_timecycle_site);
        // g_timecycle_original and the state stay: a game thread may still be inside the detour.
        g_timecycle_site = nullptr;
        g_timecycle_native = nullptr;
    }

private:
    uint64_t base_ = 0u;
    uint32_t image_size_ = 0u;
    std::vector<vise::core::CodeRange> code_;
};

void init_profile_natives(uint64_t base, uint32_t image_size, uint32_t timestamp,
                          bool stop_watchdog) noexcept
{
    if (!g_native_registry || base == 0u || image_size == 0u || timestamp != 0x6AF783D4u)
        return;
    try {
        const auto started = std::chrono::steady_clock::now();
        ProfileNatives(base, image_size).offer_all(stop_watchdog);
        const auto took = std::chrono::duration_cast<std::chrono::milliseconds>(
            std::chrono::steady_clock::now() - started);
        log_msg(VISE_LOG_INFO, "VISE game functions located in " + std::to_string(took.count()) + " ms");
    } catch (...) {
        log_msg(VISE_LOG_WARN, "VISE ran out of memory while locating game functions");
    }
}

// Lets plugins add rows to the game's pause menu. Needs the pause hooks init_game_ui_runtime installs.
void connect_pause_menu() noexcept
{
    using vise::core::GameUiRuntime;
    using vise::offline::Core;
    if (!g_core || !g_game_ui || !g_game_ui->pause_ready.load(std::memory_order_acquire)) {
        // init_game_ui_runtime has already logged why, when it knows; not repeated here.
        log_msg(VISE_LOG_WARN,
                g_pause_hook_failure_reason.empty()
                    ? std::string("VISE pause menu entries not offered: the game's pause menu was not hooked")
                    : std::string("VISE pause menu entries not offered (reason in the 'game ui:' warning above)"));
        return;
    }
    Core::PauseMenuBackend backend{
        g_game_ui.get(),
        [](void* user, std::string_view label, uint32_t* out_id) noexcept {
            return vise::core::game_ui_pause_plugin_row_add(*static_cast<GameUiRuntime*>(user), label, out_id);
        },
        [](void* user, uint32_t row_id) noexcept {
            return vise::core::game_ui_pause_plugin_row_remove(*static_cast<GameUiRuntime*>(user), row_id);
        },
        [](void* user, uint32_t row_id, bool active, bool restore_focus) noexcept {
            return vise::core::game_ui_pause_plugin_set_page_active(*static_cast<GameUiRuntime*>(user), row_id,
                                                                    active, restore_focus);
        },
        [](void* user, std::string_view label, uint32_t icon_kind, uint32_t icon_index, uint64_t icon_key,
           uint32_t* out_id) noexcept {
            return vise::core::game_ui_pause_plugin_row_add_ex(*static_cast<GameUiRuntime*>(user), label, icon_kind,
                                                               icon_index, icon_key, out_id);
        },
        [](void* user) noexcept {
            auto& ui = *static_cast<GameUiRuntime*>(user);
            std::lock_guard lock(ui.pause_mutex);
            return ui.pause_open;
        },
    };
    if (g_core->overlay_enabled()) {
        backend.plugins_ready = []() noexcept { return true; };
    }
    backend.direct_rows = g_core_config.pause_plugins_submenu ? 0u : 2u;
    backend.is_native_settings_open = [](void* user) noexcept {
        return vise::core::game_ui_any_settings_page_pending_or_active(*static_cast<GameUiRuntime*>(user));
    };
    g_core->set_pause_menu_backend(&backend);
    vise::core::game_ui_set_pause_callbacks(
        *g_game_ui,
        [](void* user, uint32_t row_id) noexcept -> int32_t {
            return static_cast<Core*>(user)->dispatch_pause_select_row(row_id) ? 1 : 0;
        },
        [](void* user, uint32_t row_id, uint32_t kind, uint64_t event_rva, void* router, void* event) noexcept
            -> int32_t {
            vise_pause_command_v1 command{};
            command.size = sizeof(command);
            command.kind = kind;
            command.event_rva = event_rva;
            command.router = router;
            command.event = event;
            return static_cast<Core*>(user)->dispatch_pause_command_row(row_id, command) ? 1 : 0;
        },
        [](void* user) noexcept { static_cast<Core*>(user)->notify_pause_menu_rebuilt(); }, g_core.get());
    log_msg(VISE_LOG_INFO, "VISE pause menu entries ready");
}

// Native VISE Settings pause menu backend (core_dll.cpp 0.9.9: ViseSettingsBridgeGuard).
struct PengvinViseSettingsState {
    std::mutex mu;
    std::filesystem::path ini_path;
    vise::offline::Core::ViseSettingsValues cached{};

    uint32_t native_page_id = 0u;
    uint32_t row_hide_cursor = 0u;
    uint32_t row_auto_skip_intro = 0u;
    uint32_t row_update_reminder = 0u;
    uint32_t row_save_blob = 0u;
    uint32_t row_luau_watch = 0u;
    uint32_t row_log_level = 0u;
    uint32_t row_game_ui_phone = 0u;
    uint32_t row_game_ui_text = 0u;
    bool (*write_fn_ptr)(void*, const vise::offline::Core::ViseSettingsValues&) noexcept = nullptr;

    void init_native_settings_page() noexcept
    {
        if (!g_game_ui->settings_pages_ready.load(std::memory_order_acquire))
            return;
        const auto* api = g_real_game_ui_api;
        if (!api || !api->settings_page_create)
            return;
        uint32_t page_id = 0u;
        if (api->settings_page_create(api->ctx, "VISE Settings", &page_id) != VISE_OK ||
            page_id == 0u)
            return;

        uint32_t tab_general = 0u;
        uint32_t tab_advanced = 0u;
        uint32_t sec_qol = 0u;
        uint32_t sec_compat = 0u;
        uint32_t sec_runtime = 0u;
        if (api->settings_page_tab_add(api->ctx, page_id, "General", &tab_general) != VISE_OK ||
            api->settings_page_tab_add(api->ctx, page_id, "Advanced", &tab_advanced) != VISE_OK ||
            api->settings_page_section_add(api->ctx, tab_general, "Quality of Life", &sec_qol) != VISE_OK ||
            api->settings_page_section_add(api->ctx, tab_general, "Compatibility", &sec_compat) != VISE_OK ||
            api->settings_page_section_add(api->ctx, tab_advanced, "Runtime & Hooks", &sec_runtime) != VISE_OK) {
            (void)api->settings_page_destroy(api->ctx, page_id);
            return;
        }

        const auto add_bool = [&](uint32_t sec, const char* label, const char* help,
                                  bool val, bool def, uint32_t& out_id) -> bool {
            vise_gameui_settings_row_desc_v1 d{};
            d.size = sizeof(d);
            d.kind = VISE_SETTINGS_ROW_BOOL;
            d.label = label;
            d.help = help;
            d.int_value = val ? 1 : 0;
            d.int_default = def ? 1 : 0;
            return api->settings_page_row_add(api->ctx, sec, &d, &out_id) == VISE_OK;
        };
        const auto add_list = [&](uint32_t sec, const char* label, const char* help,
                                  const char* const* opts, uint32_t count,
                                  int32_t val, int32_t def, uint32_t& out_id) -> bool {
            vise_gameui_settings_row_desc_v1 d{};
            d.size = sizeof(d);
            d.kind = VISE_SETTINGS_ROW_LIST;
            d.label = label;
            d.help = help;
            d.options = opts;
            d.option_count = count;
            d.int_value = val;
            d.int_default = def;
            return api->settings_page_row_add(api->ctx, sec, &d, &out_id) == VISE_OK;
        };

        static constexpr const char* kLogOpts[] = {"Error", "Warn", "Info", "Debug"};
        const bool ok =
            add_bool(sec_qol, "Hide Cursor on Controller",
                     "Automatically hides the mouse cursor while using a controller and restores it when you move the mouse or type.",
                     cached.hide_cursor, false, row_hide_cursor) &&
            add_bool(sec_qol, "Auto-Skip Title Screen",
                     "Automatically advances past the startup title screen into gameplay, even when the game is in the background. Restart required.",
                     cached.auto_skip_intro, false, row_auto_skip_intro) &&
            add_bool(sec_qol, "Update Reminder",
                     "Checks GitHub once per session and displays a subtle watermark when a newer VISE release is available.",
                     cached.update_reminder, true, row_update_reminder) &&
            add_bool(sec_compat, "Story Save Blobs",
                     "Stores plugin and script state inside story save files. Restart required.",
                     cached.enable_save_blob, true, row_save_blob) &&
            add_bool(sec_runtime, "Luau Script Hot-Reload",
                     "Watches the scripts directory and automatically reloads edited Luau scripts without restarting. Restart required.",
                     cached.enable_luau_watch, true, row_luau_watch) &&
            add_list(sec_runtime, "Log Level",
                     "Minimum severity written to vise.log. Keep Info for normal play or switch to Debug for troubleshooting. Restart required.",
                     kLogOpts, 4u, static_cast<int32_t>(cached.log_level), 2, row_log_level) &&
            add_bool(sec_runtime, "Game UI Phone Hooks",
                     "Enables VISE's native phone app, contacts, and messaging hooks. Restart required.",
                     cached.game_ui_phone, true, row_game_ui_phone) &&
            add_bool(sec_runtime, "Game UI Text Hooks",
                     "Enables VISE's custom text label and override hooks. Restart required.",
                     cached.game_ui_text, true, row_game_ui_text);
        if (!ok) {
            (void)api->settings_page_destroy(api->ctx, page_id);
            return;
        }
        native_page_id = page_id;
        vise::core::game_ui_set_settings_page_change_callback(
            *g_game_ui,
            [](void* user, uint32_t pid, uint32_t rid) noexcept {
                if (!user) return;
                auto& self = *static_cast<PengvinViseSettingsState*>(user);
                if (pid != self.native_page_id) return;
                self.on_native_row_changed(rid);
            },
            this);
    }

    void sync_native_rows() noexcept
    {
        if (native_page_id == 0u) return;
        const auto* api = &g_game_ui->api;
        if (!api->settings_page_row_set_int) return;
        vise::offline::Core::ViseSettingsValues cur{};
        {
            std::scoped_lock lk(mu);
            cached.update_reminder = vise::core::update_reminder_state().enabled();
            cur = cached;
        }
        (void)api->settings_page_row_set_int(api->ctx, row_hide_cursor, cur.hide_cursor ? 1 : 0);
        (void)api->settings_page_row_set_int(api->ctx, row_auto_skip_intro, cur.auto_skip_intro ? 1 : 0);
        (void)api->settings_page_row_set_int(api->ctx, row_update_reminder, cur.update_reminder ? 1 : 0);
        (void)api->settings_page_row_set_int(api->ctx, row_save_blob, cur.enable_save_blob ? 1 : 0);
        (void)api->settings_page_row_set_int(api->ctx, row_luau_watch, cur.enable_luau_watch ? 1 : 0);
        (void)api->settings_page_row_set_int(api->ctx, row_log_level, static_cast<int32_t>(cur.log_level));
        (void)api->settings_page_row_set_int(api->ctx, row_game_ui_phone, cur.game_ui_phone ? 1 : 0);
        (void)api->settings_page_row_set_int(api->ctx, row_game_ui_text, cur.game_ui_text ? 1 : 0);
    }

    bool open_native_page() noexcept
    {
        if (native_page_id == 0u ||
            !g_game_ui->settings_pages_ready.load(std::memory_order_acquire))
            return false;
        sync_native_rows();
        const auto* api = &g_game_ui->api;
        return api->settings_page_open &&
               api->settings_page_open(api->ctx, native_page_id) == VISE_OK;
    }

    void on_native_row_changed(uint32_t rid) noexcept
    {
        const auto* api = &g_game_ui->api;
        if (!api->settings_page_row_poll || !write_fn_ptr) return;
        int32_t iv = 0;
        int32_t chg = 0;
        if (api->settings_page_row_poll(api->ctx, rid, &iv, nullptr, &chg) != VISE_OK)
            return;
        vise::offline::Core::ViseSettingsValues next{};
        {
            std::scoped_lock lk(mu);
            next = cached;
        }
        if (rid == row_hide_cursor) next.hide_cursor = iv != 0;
        else if (rid == row_auto_skip_intro) next.auto_skip_intro = iv != 0;
        else if (rid == row_update_reminder) next.update_reminder = iv != 0;
        else if (rid == row_save_blob) next.enable_save_blob = iv != 0;
        else if (rid == row_luau_watch) next.enable_luau_watch = iv != 0;
        else if (rid == row_log_level) next.log_level = static_cast<uint8_t>(std::clamp(iv, 0, 3));
        else if (rid == row_game_ui_phone) next.game_ui_phone = iv != 0;
        else if (rid == row_game_ui_text) next.game_ui_text = iv != 0;
        else return;
        if (!write_fn_ptr(this, next)) {
            sync_native_rows();
        }
    }
};
PengvinViseSettingsState g_vise_settings_state;

uint8_t encode_settings_fg(vise::core::FrameGenCompatMode m) noexcept
{
    if (m == vise::core::FrameGenCompatMode::safe) return 1u;
    if (m == vise::core::FrameGenCompatMode::off) return 2u;
    return 0u;
}

uint8_t encode_settings_log(vise_log_level_t lvl) noexcept
{
    if (lvl == VISE_LOG_ERROR) return 0u;
    if (lvl == VISE_LOG_WARN) return 1u;
    if (lvl == VISE_LOG_DEBUG || lvl == VISE_LOG_TRACE) return 3u;
    return 2u;
}

std::string rewrite_vise_ini_key(std::string_view text, std::string_view key, std::string_view value,
                                 std::string_view alias = {})
{
    std::string out;
    out.reserve(text.size() + key.size() + value.size() + 32u);
    const char* default_eol = (text.find("\r\n") != std::string_view::npos) ? "\r\n" : "\n";
    bool in_vise = true;
    bool saw_vise_section = false;
    bool saw_any_section = false;
    bool replaced = false;
    std::size_t insert_at = std::string::npos;
    std::size_t pos = 0u;
    const auto trim = [](std::string_view s) {
        while (!s.empty() && (s.front() == ' ' || s.front() == '\t' || s.front() == '\r'))
            s.remove_prefix(1);
        while (!s.empty() && (s.back() == ' ' || s.back() == '\t' || s.back() == '\r'))
            s.remove_suffix(1);
        return s;
    };
    const auto strip_inline_comment = [](std::string_view s) {
        const std::size_t c1 = s.find(';');
        const std::size_t c2 = s.find('#');
        const std::size_t c = std::min(c1, c2);
        return (c == std::string_view::npos) ? s : s.substr(0, c);
    };
    const auto iequals = [](std::string_view a, std::string_view b) {
        if (a.size() != b.size()) return false;
        for (std::size_t i = 0; i < a.size(); ++i) {
            const char ca = (a[i] >= 'A' && a[i] <= 'Z') ? static_cast<char>(a[i] + 32) : a[i];
            const char cb = (b[i] >= 'A' && b[i] <= 'Z') ? static_cast<char>(b[i] + 32) : b[i];
            if (ca != cb) return false;
        }
        return true;
    };
    while (pos < text.size()) {
        const std::size_t nl = text.find('\n', pos);
        const std::size_t line_end = (nl == std::string_view::npos) ? text.size() : nl;
        const bool has_nl = (nl != std::string_view::npos);
        const std::string_view raw = text.substr(pos, line_end - pos);
        const bool has_cr = (!raw.empty() && raw.back() == '\r');
        const std::string_view body = has_cr ? raw.substr(0, raw.size() - 1u) : raw;
        std::string_view parse_body = body;
        if (pos == 0u && parse_body.size() >= 3u &&
            static_cast<unsigned char>(parse_body[0]) == 0xEFu &&
            static_cast<unsigned char>(parse_body[1]) == 0xBBu &&
            static_cast<unsigned char>(parse_body[2]) == 0xBFu) {
            parse_body.remove_prefix(3u);
        }
        const std::string_view no_comment = trim(strip_inline_comment(parse_body));
        const char* eol = has_cr ? "\r\n" : (has_nl ? "\n" : "");
        if (!no_comment.empty() && no_comment.front() == '[' && no_comment.back() == ']') {
            if (in_vise && saw_vise_section && !replaced && insert_at == std::string::npos)
                insert_at = out.size();
            const std::string_view sec = trim(no_comment.substr(1, no_comment.size() - 2u));
            saw_any_section = true;
            in_vise = iequals(sec, "vise");
            if (in_vise) saw_vise_section = true;
            out.append(raw);
            if (has_nl) out.push_back('\n');
            pos = has_nl ? (nl + 1u) : text.size();
            continue;
        }
        if (in_vise && !no_comment.empty()) {
            const std::size_t eq_in_nc = no_comment.find('=');
            if (eq_in_nc != std::string_view::npos) {
                const std::string_view k = trim(no_comment.substr(0, eq_in_nc));
                const bool match = iequals(k, key) || (!alias.empty() && iequals(k, alias));
                if (match) {
                    if (!replaced) {
                        const std::size_t eq_raw = body.find('=');
                        if (eq_raw != std::string_view::npos) {
                            std::size_t val_start = eq_raw + 1u;
                            while (val_start < body.size() &&
                                   (body[val_start] == ' ' || body[val_start] == '\t'))
                                ++val_start;
                            const std::size_t c1 = body.find(';', val_start);
                            const std::size_t c2 = body.find('#', val_start);
                            const std::size_t comment_pos = std::min(c1, c2);
                            std::size_t val_end =
                                (comment_pos == std::string_view::npos) ? body.size() : comment_pos;
                            while (val_end > val_start &&
                                   (body[val_end - 1u] == ' ' || body[val_end - 1u] == '\t'))
                                --val_end;
                            out.append(body.substr(0, val_start));
                            out.append(value);
                            out.append(body.substr(val_end));
                            out.append(eol);
                        } else {
                            out.append(key);
                            out.append(" = ");
                            out.append(value);
                            out.append(eol);
                        }
                        replaced = true;
                    }
                    pos = has_nl ? (nl + 1u) : text.size();
                    continue;
                }
            }
        }
        out.append(raw);
        if (has_nl) out.push_back('\n');
        pos = has_nl ? (nl + 1u) : text.size();
    }
    if (!replaced) {
        std::string line;
        line.append(key);
        line.append(" = ");
        line.append(value);
        line.append(default_eol);
        if (insert_at != std::string::npos) {
            out.insert(insert_at, line);
        } else {
            if (!out.empty() && out.back() != '\n')
                out.append(default_eol);
            if (out.empty() || (!saw_vise_section && saw_any_section)) {
                if (!out.empty())
                    out.append(default_eol);
                out.append("[vise]");
                out.append(default_eol);
            }
            out.append(line);
        }
    }
    return out;
}

void connect_vise_settings() noexcept
{
    if (!g_core)
        return;
    {
        std::scoped_lock lk(g_vise_settings_state.mu);
        if (!g_core_config_path.empty())
            g_vise_settings_state.ini_path = g_core_config_path;
        else if (!g_data_dir.empty())
            g_vise_settings_state.ini_path = std::filesystem::path(g_data_dir) / "vise.ini";
        else
            g_vise_settings_state.ini_path.clear();

        auto& c = g_vise_settings_state.cached;
        c.hide_cursor = g_core_config.hide_cursor;
        c.auto_skip_intro = g_core_config.auto_skip_intro;
        c.skip_intro_videos = g_core_config.skip_intro_videos;
        c.update_reminder = g_core_config.update_reminder;
        c.frame_gen_compat = encode_settings_fg(g_core_config.frame_gen_compat);
        c.enable_luau_watch = g_core_config.enable_luau_watch;
        c.enable_save_blob = g_core_config.enable_save_blob;
        c.log_level = encode_settings_log(g_core_config.min_log_level);
        c.game_ui_phone = g_core_config.game_ui_phone;
        c.game_ui_text = g_core_config.game_ui_text;
    }
    vise::offline::Core::ViseSettingsBackend b{};
    b.user = &g_vise_settings_state;
    b.read = [](void* user, vise::offline::Core::ViseSettingsValues* out) noexcept {
        if (!user || !out) return;
        auto& self = *static_cast<PengvinViseSettingsState*>(user);
        std::scoped_lock lk(self.mu);
        self.cached.update_reminder = vise::core::update_reminder_state().enabled();
        *out = self.cached;
    };
    b.write = [](void* user, const vise::offline::Core::ViseSettingsValues& v) noexcept -> bool {
        if (!user) return false;
        auto& self = *static_cast<PengvinViseSettingsState*>(user);
        try {
            std::scoped_lock lk(self.mu);
            if (self.ini_path.empty())
                return false;
            const auto prev = self.cached;
            std::string content;
            std::error_code ec;
            const bool existed = std::filesystem::exists(self.ini_path, ec);
            if (ec) {
                log_unfiltered(VISE_LOG_WARN, "vise settings: could not stat vise.ini; skipping save");
                return false;
            }
            if (existed) {
                std::ifstream in(self.ini_path, std::ios::binary);
                if (!in.is_open()) {
                    log_unfiltered(VISE_LOG_WARN, "vise settings: could not open vise.ini for reading; skipping save");
                    return false;
                }
                content.assign(std::istreambuf_iterator<char>(in), std::istreambuf_iterator<char>());
                if (in.bad()) {
                    log_unfiltered(VISE_LOG_WARN, "vise settings: read error on vise.ini; skipping save");
                    return false;
                }
            }
            const auto bstr = [](bool flag) -> std::string_view { return flag ? "true" : "false"; };
            const auto fgstr = [](uint8_t m) -> std::string_view {
                if (m == 1u) return "safe";
                if (m == 2u) return "off";
                return "auto";
            };
            const auto logstr = [](uint8_t l) -> std::string_view {
                if (l == 0u) return "error";
                if (l == 1u) return "warn";
                if (l == 3u) return "debug";
                return "info";
            };
            if (v.hide_cursor != prev.hide_cursor)
                content = rewrite_vise_ini_key(content, "hide_cursor", bstr(v.hide_cursor));
            if (v.auto_skip_intro != prev.auto_skip_intro)
                content = rewrite_vise_ini_key(content, "auto_skip_intro", bstr(v.auto_skip_intro));
            if (v.skip_intro_videos != prev.skip_intro_videos)
                content = rewrite_vise_ini_key(content, "skip_intro_videos", bstr(v.skip_intro_videos));
            if (v.update_reminder != prev.update_reminder)
                content = rewrite_vise_ini_key(content, "update_reminder", bstr(v.update_reminder), "check_updates");
            if (v.frame_gen_compat != prev.frame_gen_compat)
                content = rewrite_vise_ini_key(content, "frame_gen_compat", fgstr(v.frame_gen_compat));
            if (v.enable_luau_watch != prev.enable_luau_watch)
                content = rewrite_vise_ini_key(content, "enable_luau_watch", bstr(v.enable_luau_watch));
            if (v.enable_save_blob != prev.enable_save_blob)
                content = rewrite_vise_ini_key(content, "enable_save_blob", bstr(v.enable_save_blob));
            if (v.log_level != prev.log_level)
                content = rewrite_vise_ini_key(content, "log_level", logstr(v.log_level));
            if (v.game_ui_phone != prev.game_ui_phone)
                content = rewrite_vise_ini_key(content, "game_ui_phone", bstr(v.game_ui_phone));
            if (v.game_ui_text != prev.game_ui_text)
                content = rewrite_vise_ini_key(content, "game_ui_text", bstr(v.game_ui_text));

            if (const auto parent = self.ini_path.parent_path(); !parent.empty())
                std::filesystem::create_directories(parent, ec);
            std::filesystem::path tmp_path = self.ini_path;
            tmp_path += ".tmp";
            bool write_ok = false;
            {
                std::ofstream out(tmp_path, std::ios::binary | std::ios::trunc);
                if (out.is_open()) {
                    out.write(content.data(), static_cast<std::streamsize>(content.size()));
                    out.flush();
                    write_ok = out.good();
                }
            }
            std::error_code ren_ec;
            if (write_ok)
                std::filesystem::rename(tmp_path, self.ini_path, ren_ec);
            if (!write_ok || ren_ec) {
                std::error_code rm_ec;
                std::filesystem::remove(tmp_path, rm_ec);
                log_unfiltered(VISE_LOG_WARN, "vise settings: failed to save vise.ini atomically");
                return false;
            }
            self.cached = v;
            if (v.update_reminder != prev.update_reminder)
                vise::port::update_reminder::set_enabled(v.update_reminder);
            if (v.hide_cursor != prev.hide_cursor)
                vise::port::qol_set_hide_cursor(v.hide_cursor, log_unfiltered);
            return true;
        } catch (...) {
            return false;
        }
    };
    g_vise_settings_state.write_fn_ptr = b.write;
    if (g_game_ui && g_real_game_ui_api) {
        g_vise_settings_state.init_native_settings_page();
        if (g_vise_settings_state.native_page_id)
            b.open_native = [](void* user) noexcept {
                return static_cast<PengvinViseSettingsState*>(user)->open_native_page();
            };
    }
    g_core->set_vise_settings_backend(&b);
}

vise::offline::Core::PauseInput sample_pengvin_pause_input(const pengvin_overlay_t* surface) noexcept
{
    using Input = vise::offline::Core::PauseInput;
    Input input{};
    if (!g_host)
        return input;
    if (g_host->input.window_focused && !g_host->input.window_focused())
        return input;
    if (g_host->input.pad_state) {
        constexpr float kStickThresh = 14000.0f / 32767.0f;
        static uint32_t last_active_slot = 4u;
        static Input::GamepadKind last_active_kind = Input::GamepadKind::xbox;
        bool last_active_connected = false;
        bool have_fallback_kind = false;
        Input::GamepadKind fallback_kind = Input::GamepadKind::xbox;
        for (uint32_t slot = 0u; slot < 4u; ++slot) {
            pengvin_pad_t pad{};
            if (!g_host->input.pad_state(slot, &pad))
                continue;
            input.pad_connected = true;
            uint32_t bits = 0u;
            if ((pad.buttons & PENGVIN_PAD_DPAD_UP) || pad.left_y > kStickThresh) bits |= Input::up;
            if ((pad.buttons & PENGVIN_PAD_DPAD_DOWN) || pad.left_y < -kStickThresh) bits |= Input::down;
            if ((pad.buttons & PENGVIN_PAD_DPAD_LEFT) || pad.left_x < -kStickThresh) bits |= Input::left;
            if ((pad.buttons & PENGVIN_PAD_DPAD_RIGHT) || pad.left_x > kStickThresh) bits |= Input::right;
            if (pad.buttons & PENGVIN_PAD_LEFT_SHOULDER) bits |= Input::lb;
            if (pad.buttons & PENGVIN_PAD_RIGHT_SHOULDER) bits |= Input::rb;
            if (pad.buttons & PENGVIN_PAD_A) bits |= Input::accept;
            if (pad.buttons & PENGVIN_PAD_B) bits |= Input::back;
            Input::GamepadKind kind = Input::GamepadKind::xbox;
            if (g_host->input.pad_vendor) {
                const pengvin_pad_vendor_t vendor = g_host->input.pad_vendor(slot);
                if (vendor == PENGVIN_PAD_VENDOR_PLAYSTATION)
                    kind = Input::GamepadKind::playstation;
                else if (vendor == PENGVIN_PAD_VENDOR_SWITCH)
                    kind = Input::GamepadKind::nintendo;
            }
            if (!have_fallback_kind) {
                fallback_kind = kind;
                have_fallback_kind = true;
            }
            if (slot == last_active_slot) {
                last_active_connected = true;
                last_active_kind = kind;
            }
            if (bits != 0u) {
                last_active_slot = slot;
                last_active_kind = kind;
                last_active_connected = true;
            }
            input.pad |= bits;
        }
        if (last_active_connected) {
            input.pad_kind = last_active_kind;
        } else {
            last_active_slot = 4u;
            if (have_fallback_kind)
                input.pad_kind = fallback_kind;
        }
    }
    if (g_host->input.is_key_down) {
        const auto down = [](uint8_t vk) { return g_host->input.is_key_down(vk); };
        if (down(PENGVIN_VK_UP) || down(PENGVIN_VK_W)) input.held |= Input::up;
        if (down(PENGVIN_VK_DOWN) || down(PENGVIN_VK_S)) input.held |= Input::down;
        if (down(PENGVIN_VK_LEFT) || down(PENGVIN_VK_A)) input.held |= Input::left;
        if (down(PENGVIN_VK_RIGHT) || down(PENGVIN_VK_D)) input.held |= Input::right;
        if (down(PENGVIN_VK_Q)) input.held |= Input::lb;
        if (down(PENGVIN_VK_E)) input.held |= Input::rb;
        if (down(PENGVIN_VK_RETURN) || down(PENGVIN_VK_SPACE)) input.held |= Input::accept;
        if (down(PENGVIN_VK_ESCAPE) || down(PENGVIN_VK_BACK)) input.held |= Input::back;
    }
    const pengvin_host_api_t* const more_host = PENGVIN_VISE_HOST_WITH(input_more);
    const uint32_t mouse_btns = (more_host && more_host->input_more.mouse_buttons)
                                    ? more_host->input_more.mouse_buttons(more_host->input_more.ctx)
                                    : g_pause_mouse_buttons.load(std::memory_order_acquire);
    if ((mouse_btns & 1u) != 0u) input.held |= Input::click;
    if ((mouse_btns & 2u) != 0u) input.held |= Input::back;
    if (surface) {
        vise::port::UiPointer pointer{};
        pengvin_pointer_view_t view{};
        view.size = sizeof(view);
        if (more_host && more_host->input_more.pointer_view &&
            more_host->input_more.pointer_view(more_host->input_more.ctx, &view) &&
            (view.flags & PENGVIN_POINTER_IN_WINDOW) != 0u) {
            input.x = view.x * surface->width;
            input.y = view.y * surface->height;
        } else if (g_host->input.pointer_pos && g_host->input.pointer_pos(&pointer.x, &pointer.y)) {
            pointer.valid = true;
            if (g_host->memory_ext.output_size) {
                uint32_t output_w = 0u, output_h = 0u;
                g_host->memory_ext.output_size(g_host->memory_ext.ctx, &output_w, &output_h);
                vise::port::output_to_overlay(pointer, static_cast<float>(output_w), static_cast<float>(output_h),
                                              surface->width, surface->height);
            }
            input.x = pointer.x;
            input.y = pointer.y;
        }
    }
    return input;
}

void init_vise_071_natives(uint64_t base, uint32_t image_size, uint32_t timestamp) noexcept
{
    if (!g_native_registry || base == 0u || image_size == 0u || timestamp != 0x6AF783D4u)
        return;

    // 1. VISE::_SHOW_SUBTITLE & VISE::_CLEAR_SUBTITLE
    g_subtitle_native = std::make_unique<vise::core::SubtitleNative>();
    if (const char* refused = vise::core::resolve_subtitle(static_cast<uintptr_t>(base), image_size,
                                                           g_subtitle_native->game)) {
        log_msg(VISE_LOG_WARN, std::string("VISE::_SHOW_SUBTITLE not offered: ") + refused);
        g_subtitle_native.reset();
    } else {
        g_subtitle_native->thread_ready = &pengvin_has_title_thread_tls;
        g_subtitle_native->on_fault = [](const char* step, const void*, const vise::core::FaultReport&) noexcept {
            log_msg(VISE_LOG_WARN, std::string("VISE::_SHOW_SUBTITLE faulted in ") + (step ? step : "?"));
        };
        if (g_native_registry->register_native(vise::core::subtitle_show_native_hash,
                                               &vise::core::subtitle_show_native, g_subtitle_native.get(),
                                               vise::core::subtitle_show_native_name) == VISE_OK &&
            g_native_registry->register_native(vise::core::subtitle_clear_native_hash,
                                               &vise::core::subtitle_clear_native, g_subtitle_native.get(),
                                               vise::core::subtitle_clear_native_name) == VISE_OK) {
            log_msg(VISE_LOG_INFO, "VISE::_SHOW_SUBTITLE and VISE::_CLEAR_SUBTITLE ready");
        }
    }

    // 2. VISE::_ADD_CASH, VISE::_GET_BANK_BALANCE, VISE::_LX_BANK
    g_cash_native = std::make_unique<vise::core::CashNative>();
    if (const char* refused = vise::core::resolve_cash(static_cast<uintptr_t>(base), g_cash_native->game)) {
        log_msg(VISE_LOG_WARN, std::string("VISE::_ADD_CASH not offered: ") + refused);
        g_cash_native.reset();
    } else {
        g_cash_native->notify_field = &vise::core::game_ui_notify_field;
        g_cash_native->log = [](bool warn, const char* line) {
            log_msg(warn ? VISE_LOG_WARN : VISE_LOG_INFO, line ? line : "");
        };
        if (g_native_registry->register_native(vise::core::cash_native_hash,
                                               &vise::core::cash_native, g_cash_native.get(),
                                               vise::core::cash_native_name) == VISE_OK) {
            log_msg(VISE_LOG_INFO, "VISE::_ADD_CASH ready");
        }
        if (g_cash_native->game.get_bank_total) {
            (void)g_native_registry->register_native(vise::core::bank_balance_native_hash,
                                                     &vise::core::bank_balance_native, g_cash_native.get(),
                                                     vise::core::bank_balance_native_name);
            (void)g_native_registry->register_native(vise::core::lx_bank_native_hash,
                                                     &vise::core::bank_balance_native, g_cash_native.get(),
                                                     vise::core::lx_bank_native_name);
            log_msg(VISE_LOG_INFO, "VISE::_GET_BANK_BALANCE and VISE::_LX_BANK ready");
        }
        if (g_cash_native->game.has_bank_credit()) {
            (void)g_native_registry->register_native(vise::core::bank_credit_native_hash,
                                                     &vise::core::bank_credit_native, g_cash_native.get(),
                                                     vise::core::bank_credit_native_name);
            (void)g_native_registry->register_native(vise::core::bank_room_native_hash,
                                                     &vise::core::bank_room_native, g_cash_native.get(),
                                                     vise::core::bank_room_native_name);
            log_msg(VISE_LOG_INFO, "VISE::_BANK_CREDIT and VISE::_BANK_ROOM ready");
        }
        if (g_cash_native->game.has_bank_debit() &&
            g_native_registry->register_native(vise::core::bank_debit_native_hash,
                                               &vise::core::bank_debit_native, g_cash_native.get(),
                                               vise::core::bank_debit_native_name) == VISE_OK)
            log_msg(VISE_LOG_INFO, std::string(vise::core::bank_debit_native_name) + " ready");
    }

    // 3. VISE::_CREATE_OBJECT (1.0.2.1 verified RVAs + byte check)
    {
        constexpr uint32_t kPinTaskRva = 0x0381A110u;
        constexpr uint32_t kUnpinTaskRva = 0x0205D410u;
        constexpr uint32_t kCreateObjectRva = 0x04C129C0u;
        constexpr uint32_t kRequestModelRva = 0x04461060u;
        constexpr std::array<uint8_t, 13> kPinPrefix = {
            0x41, 0x57, 0x41, 0x56, 0x41, 0x54, 0x56, 0x57, 0x53, 0x48, 0x83, 0xEC, 0x38,
        };
        constexpr std::array<uint8_t, 13> kUnpinPrefix = {
            0x41, 0x57, 0x41, 0x56, 0x41, 0x54, 0x56, 0x57, 0x53, 0x48, 0x83, 0xEC, 0x28,
        };
        std::array<uint8_t, 13> pin_got{};
        std::array<uint8_t, 13> unpin_got{};
        if (kCreateObjectRva < image_size && kRequestModelRva < image_size &&
            read_title_bytes(static_cast<uintptr_t>(base + kPinTaskRva), pin_got.data(), pin_got.size()) &&
            read_title_bytes(static_cast<uintptr_t>(base + kUnpinTaskRva), unpin_got.data(), unpin_got.size()) &&
            pin_got == kPinPrefix && unpin_got == kUnpinPrefix) {
            g_object_spawn_native = std::make_unique<vise::core::ObjectSpawnNative>();
            g_object_spawn_native->game.create_object = reinterpret_cast<void*>(static_cast<uintptr_t>(base + kCreateObjectRva));
            g_object_spawn_native->game.request_model = reinterpret_cast<void*>(static_cast<uintptr_t>(base + kRequestModelRva));
            // game.has_model_loaded is wired in ProfileNatives::offer_spawns once PE executable ranges are checked.
            g_object_spawn_native->natives = g_native_registry.get();
            g_object_spawn_native->find_object_task_token = &pengvin_find_object_task_token;
            g_object_spawn_native->thread_ready = &pengvin_has_title_thread_tls;
            g_object_spawn_native->pin_task = reinterpret_cast<void (VISE_OBJSPAWN_GAME_CALL *)(void*, void*)>(
                static_cast<uintptr_t>(base + kPinTaskRva));
            g_object_spawn_native->unpin_task = reinterpret_cast<void (VISE_OBJSPAWN_GAME_CALL *)(void*, void*)>(
                static_cast<uintptr_t>(base + kUnpinTaskRva));
            g_object_spawn_native->collector = &pengvin_ped_collector;
            g_object_spawn_native->finished = &pengvin_ped_task_finished;
            g_object_spawn_native->on_fault = [](const char* step, const void*, const vise::core::FaultReport&) noexcept {
                log_msg(VISE_LOG_WARN, std::string("VISE::_CREATE_OBJECT faulted in ") + (step ? step : "?"));
            };
            if (g_native_registry->register_native(vise::core::object_spawn_native_hash,
                                                   &vise::core::object_spawn_native, g_object_spawn_native.get(),
                                                   vise::core::object_spawn_native_name) == VISE_OK) {
                (void)vise::core::register_object_spawn_poll(*g_native_registry, *g_object_spawn_native);
                log_msg(VISE_LOG_INFO, "VISE::_CREATE_OBJECT ready (OBJECT::CREATE_OBJECT_NO_OFFSET)");
            }
        } else {
            log_msg(VISE_LOG_WARN, "VISE::_CREATE_OBJECT not offered: task helper bytes differ");
        }
    }

    // 4. VISE::_SET_INTERACTION_PROMPT_TEXT via code locator
    {
        using namespace vise::core;
        std::vector<LocatorStep> steps;
        {
            LocatorStep s{};
            s.name = "set_text";
            s.scan = "41 56 56 57 53 48 83 EC 38 48 89 D3 E8 ?? ?? ?? ?? 48 85 DB 0F 84 ?? ?? ?? ?? 48 89 C6 48 85 C0 0F 84 ?? ?? ?? ??";
            steps.push_back(std::move(s));
        }
        {
            LocatorStep s{};
            s.name = "impl";
            s.scan = "56 48 83 EC 20 89 CE 48 89 D1 E8 ?? ?? ?? ?? 89 F1 48 89 C2 48 83 C4 20 5E E9 ?? ?? ?? ??";
            s.refs[0] = LocatorRef{0x1Au, "set_text"};
            steps.push_back(std::move(s));
        }
        {
            LocatorStep s{};
            s.name = "handler";
            s.scan = "56 48 83 EC 30 83 79 10 00 48 89 CE 0F 88 ?? ?? ?? ?? 48 8D 0D ?? ?? ?? ?? E8 ?? ?? ?? ?? 48 8B 06 48 8B 0D ?? ?? ?? ?? 48 8B 50 08";
            s.refs[0] = LocatorRef{0x88u, "impl"};
            steps.push_back(std::move(s));
        }
        {
            LocatorStep s{};
            s.name = "native_lock";
            s.from = "handler";
            s.rel32 = 0x15u;
            steps.push_back(std::move(s));
        }
        {
            LocatorStep s{};
            s.name = "lock";
            s.from = "handler";
            s.rel32 = 0x1Au;
            s.expect = "41 57 41 56 56 57 55 53 48 83 EC 28 8B 69 1C 48";
            steps.push_back(std::move(s));
        }
        {
            LocatorStep s{};
            s.name = "unlock";
            s.from = "handler";
            s.rel32 = 0x94u;
            s.expect = "48 8B 01 FF 49 10 75 ?? 49 B8 00 00 00 00 FF FF";
            steps.push_back(std::move(s));
        }

        const std::span<const std::byte> image_bytes(
            reinterpret_cast<const std::byte*>(static_cast<uintptr_t>(base)), image_size);
        const auto code_ranges = executable_code_ranges(image_bytes, image_size);
        const LocatorImage loc_img{image_bytes, code_ranges};
        const auto located = locate_code(steps, loc_img);
        InteractionTextHook hook{};
        g_interaction_text_native = std::make_unique<InteractionTextNative>();
        if (located.ok && interaction_text_from_located(located, hook) &&
            resolve_interaction_text(hook, base, image_size, g_interaction_text_native->game)) {
            g_interaction_text_native->thread_ready = &pengvin_has_title_thread_tls;
            g_interaction_text_native->on_fault = [](const char* step, const void*, const FaultReport&) noexcept {
                log_msg(VISE_LOG_WARN, std::string("VISE::_SET_INTERACTION_PROMPT_TEXT faulted in ") + (step ? step : "?"));
            };
            if (g_native_registry->register_native(interaction_text_native_hash,
                                                   &interaction_text_native, g_interaction_text_native.get(),
                                                   interaction_text_native_name) == VISE_OK) {
                log_msg(VISE_LOG_INFO, "VISE::_SET_INTERACTION_PROMPT_TEXT ready");
            }
        } else {
            log_msg(VISE_LOG_WARN, "VISE::_SET_INTERACTION_PROMPT_TEXT not offered: " + located.error);
            g_interaction_text_native.reset();
        }
    }

    // 5. VISE::_SET_ENTITY_CAN_BREAK (1.0.2.1 verified RVAs + byte check)
    {
        g_frag_breaking_native = std::make_unique<vise::core::FragBreakingNative>();
        if (const char* refused = vise::core::resolve_frag_breaking(
                static_cast<uintptr_t>(base), g_frag_breaking_native->game)) {
            log_msg(VISE_LOG_WARN,
                    std::string("VISE::_SET_ENTITY_CAN_BREAK not offered: ") + refused);
            g_frag_breaking_native.reset();
        } else {
            g_frag_breaking_native->thread_ready = &pengvin_has_title_thread_tls;
            g_frag_breaking_native->on_fault = [](const void*, const vise::core::FaultReport&) noexcept {
                log_msg(VISE_LOG_WARN, "VISE::_SET_ENTITY_CAN_BREAK faulted; disabled");
            };
            if (g_native_registry->register_native(
                    vise::core::frag_breaking_native_hash, &vise::core::frag_breaking_native,
                    g_frag_breaking_native.get(), vise::core::frag_breaking_native_name) ==
                VISE_OK) {
                log_msg(VISE_LOG_INFO, "VISE::_SET_ENTITY_CAN_BREAK ready");
            }
        }
    }
}

#include "luau_services.inc"

// Luau spawn rules run before the matching title spawn entry points.
vise::core::SpawnInterceptor g_spawn_interceptor;
std::array<std::atomic<void*>, 3> g_spawn_sites{};
// PengVIn publishes each original before patching the title entry point.
alignas(std::atomic_ref<uintptr_t>::required_alignment)
std::array<uintptr_t, 3> g_spawn_originals{};
std::array<std::atomic<bool>, 3> g_spawn_faulted{};

struct PedInterceptEvalCtx {
    TitleNativeContext* call_ctx = nullptr;
    bool blocked = false;
};

void ped_intercept_eval_thunk(void* raw)
{
    auto& state = *static_cast<PedInterceptEvalCtx*>(raw);
    auto* ctx = state.call_ctx;
    if (!ctx || !ctx->args || !ctx->ret || ctx->argc < 4)
        return;
    const uint64_t model = ctx->args[0];
    const uint64_t pos_lo = ctx->args[1];
    const uint64_t pos_hi = ctx->args[2];
    const float x = std::bit_cast<float>(static_cast<uint32_t>(pos_lo));
    const float y = std::bit_cast<float>(static_cast<uint32_t>(pos_lo >> 32u));
    const float z = std::bit_cast<float>(static_cast<uint32_t>(pos_hi));
    const float heading = std::bit_cast<float>(static_cast<uint32_t>(ctx->args[3]));
    if (model == 0u || !std::isfinite(x) || !std::isfinite(y) ||
        !std::isfinite(z) || !std::isfinite(heading)) {
        return;
    }
    vise::core::SpawnRequest req{};
    req.kind = vise::core::SpawnKind::ped;
    req.source = vise::core::SpawnSource::game_hook;
    req.model_hash = model;
    req.x = x;
    req.y = y;
    req.z = z;
    req.heading = heading;
    const vise::core::SpawnDecision decision = g_spawn_interceptor.evaluate(req);
    if (decision.action == vise::core::SpawnAction::block) {
        ctx->ret[0] = 0u;
        state.blocked = true;
    } else if (decision.action == vise::core::SpawnAction::replace && decision.model_hash != 0u) {
        ctx->args[0] = decision.model_hash;
    }
}

struct VehicleInterceptEvalCtx {
    vise::core::VehicleCreateRequest* req = nullptr;
    int32_t* status = nullptr;
    bool blocked = false;
};

void vehicle_intercept_eval_thunk(void* raw)
{
    auto& state = *static_cast<VehicleInterceptEvalCtx*>(raw);
    auto* req = state.req;
    if (!req)
        return;
    const uint64_t model = req->model;
    const float x = req->position.x;
    const float y = req->position.y;
    const float z = req->position.z;
    const float heading = req->heading;
    if (model == 0u || !std::isfinite(x) || !std::isfinite(y) ||
        !std::isfinite(z) || !std::isfinite(heading)) {
        return;
    }
    vise::core::SpawnRequest sreq{};
    sreq.kind = vise::core::SpawnKind::vehicle;
    sreq.source = vise::core::SpawnSource::game_hook;
    sreq.model_hash = model;
    sreq.x = x;
    sreq.y = y;
    sreq.z = z;
    sreq.heading = heading;
    const vise::core::SpawnDecision decision = g_spawn_interceptor.evaluate(sreq);
    if (decision.action == vise::core::SpawnAction::block) {
        if (state.status)
            *state.status = 0;
        state.blocked = true;
    } else if (decision.action == vise::core::SpawnAction::replace && decision.model_hash != 0u) {
        req->model = decision.model_hash;
    }
}


template <size_t Index>
void VISE_GAME_CALL spawn_ped_detour(TitleNativeContext* ctx)
{
    const auto original = reinterpret_cast<void (VISE_GAME_CALL *)(TitleNativeContext*)>(
        std::atomic_ref(g_spawn_originals[Index]).load(std::memory_order_acquire));
    if (!original)
        return;
    if (!g_spawn_faulted[Index].load(std::memory_order_acquire) &&
        g_spawn_interceptor.should_intercept_game_spawn()) {
        PedInterceptEvalCtx eval{ctx};
        if (vise::core::invoke_guarded(&ped_intercept_eval_thunk, &eval).faulted) {
            g_spawn_faulted[Index].store(true, std::memory_order_release);
            constexpr size_t other = 1 - Index;
            g_spawn_interceptor.set_ped_game_hook_active(
                g_spawn_sites[other].load(std::memory_order_acquire) &&
                !g_spawn_faulted[other].load(std::memory_order_acquire));
            log_msg(VISE_LOG_WARN, "spawn intercept: ped hook disabled after a fault");
        } else if (eval.blocked) {
            return;
        }
    }
    original(ctx);
}

uint32_t VISE_GAME_CALL spawn_vehicle_detour(vise::core::VehicleCreateRequest* req,
                                            const void* callbacks, int32_t* status)
{
    using Submit = uint32_t (VISE_GAME_CALL *)(vise::core::VehicleCreateRequest*, const void*, int32_t*);
    const auto original = reinterpret_cast<Submit>(
        std::atomic_ref(g_spawn_originals[2]).load(std::memory_order_acquire));
    if (!original)
        return vise::core::vehicle_create_no_request;
    if (!g_spawn_faulted[2].load(std::memory_order_acquire) &&
        g_spawn_interceptor.should_intercept_game_spawn()) {
        VehicleInterceptEvalCtx eval{req, status};
        if (vise::core::invoke_guarded(&vehicle_intercept_eval_thunk, &eval).faulted) {
            g_spawn_faulted[2].store(true, std::memory_order_release);
            g_spawn_interceptor.set_vehicle_game_hook_active(false);
            log_msg(VISE_LOG_WARN, "spawn intercept: vehicle hook disabled after a fault");
        } else if (eval.blocked) {
            return vise::core::vehicle_create_no_request;
        }
    }
    return original(req, callbacks, status);
}

void install_spawn_hooks(void*) noexcept
{
    static constexpr std::array<uint8_t, 11> outfit_prologue{
        0x56, 0x57, 0x53, 0x48, 0x83, 0xEC, 0x70, 0x83, 0x79, 0x10, 0x00,
    };
    static constexpr std::array<uint8_t, 15> variant_prologue{
        0x56, 0x57, 0x55, 0x53, 0x48, 0x81, 0xEC, 0x88,
        0x00, 0x00, 0x00, 0x83, 0x79, 0x10, 0x00,
    };
    static constexpr std::array<uint8_t, 21> submit_prologue{
        0x41, 0x56, 0x56, 0x57, 0x53, 0x48, 0x81, 0xEC,
        0x68, 0x08, 0x00, 0x00, 0xC5, 0x78, 0x29, 0xBC,
        0x24, 0x50, 0x08, 0x00, 0x00,
    };


    const auto base = g_host->title_base;
    const auto size = g_host->title_image_size;
    const auto install = [&](size_t index, uintptr_t address, std::span<const uint8_t> bytes,
                             size_t moved, void* detour, const char* failure) {
        std::array<uint8_t, 21> found{};
        if (address >= base && address - base < size && bytes.size() <= size - (address - base) &&
            pengvin_vise_title_code(reinterpret_cast<const void*>(address), found.data(), bytes.size()) &&
            std::equal(bytes.begin(), bytes.end(), found.begin())) {
            auto* site = reinterpret_cast<void*>(address);
            g_spawn_sites[index].store(site, std::memory_order_release);
            // Taken out again by remove_site_detour at shutdown.
            if (pengvin_vise_install_detour(site, bytes.data(), moved, detour,
                                            reinterpret_cast<void**>(&g_spawn_originals[index])))
                return true;
            g_spawn_sites[index].store(nullptr, std::memory_order_release);
        }
        log_msg(VISE_LOG_WARN, failure);
        return false;
    };
    const bool outfit = install(0, base + 0x04BC8DC0u, outfit_prologue, 7u,
                                reinterpret_cast<void*>(&spawn_ped_detour<0>),
                                "spawn intercept: outfit hook unavailable");
    const bool variant = install(1, base + 0x04BC8CF0u, variant_prologue, 11u,
                                 reinterpret_cast<void*>(&spawn_ped_detour<1>),
                                 "spawn intercept: outfit variant hook unavailable");
    const bool vehicle = install(2, g_vehicle_create_native
                                     ? reinterpret_cast<uintptr_t>(g_vehicle_create_native->game.submit) : 0,
                                 submit_prologue, 5u, reinterpret_cast<void*>(&spawn_vehicle_detour),
                                 "spawn intercept: vehicle hook unavailable");
    g_spawn_interceptor.set_game_hooks_active(outfit || variant, vehicle);
}

std::unique_ptr<vise::offline::Core::Plugin> g_menu_plugin;
std::unique_ptr<vise::offline::Core::Plugin> g_vfs_plugin;

// /v1/plugins: upstream PluginManager::loaded_names(), under the dispatch lock as there. The built-in
// plugins go by the file names they have on Windows.
std::vector<vise::core::DevBridgePluginInfo> dev_bridge_plugins()
{
    std::vector<vise::core::DevBridgePluginInfo> out;
    std::scoped_lock dispatch_lock(g_dispatch_mutex);
    // A plugin quarantined after a fault is listed as faulted and not loaded.
    const auto add_builtin = [&out](const std::unique_ptr<vise::offline::Core::Plugin>& plugin, const char* name) {
        if (!plugin)
            return;
        const bool faulted = plugin->faulted();
        if (faulted || plugin->info())
            out.push_back({name, "", !faulted, faulted});
    };
    add_builtin(g_luau_plugin, "vise-luau.asi");
    add_builtin(g_menu_plugin, "vise-menu.asi");
    add_builtin(g_console_plugin, "vise-console.asi");
    std::scoped_lock lock(g_children_mutex);
    for (const auto& child : g_children) {
        if (!child || !child->session)
            continue;
        const bool faulted = child->session->faulted();
        if (faulted || child->session->info())
            out.push_back({child->name, "", !faulted, faulted});
    }
    return out;
}

}  // namespace

extern "C" {

static bool stand_in_tick(uintptr_t, uintptr_t thread, uint32_t frame) noexcept;

bool pengvin_vise_init(const pengvin_host_api_t* host, const char* scripts_dir) noexcept
{
    if (!host) return false;
    g_host = host = pengvin_vise_host_catching_faults(host);
    const auto directory = std::filesystem::path(std::string(
        reinterpret_cast<const char*>(host->data_dir.data), host->data_dir.len));
    if (directory.is_absolute()) {
        // Luau scripts publish VISE Menu pages through files here (upstream uses %LOCALAPPDATA%\VISE).
        vise::luau::set_menu_bridge_dir(directory);
        vise_menu::global_plugin_menu_registry().set_json_bridge_paths(
            directory / "custom_menu.json", directory / "custom_menu_cmd.json");
        (void)vise::luau::write_menu_bridge_json(R"({"menus":[]})");
    }
    g_scripts_dir = (scripts_dir && *scripts_dir) ? std::string(scripts_dir) : std::string();
    if (host->mod_dir.data && host->mod_dir.len > 0u)
        g_mod_dir.assign(reinterpret_cast<const char*>(host->mod_dir.data), host->mod_dir.len);
    else
        g_mod_dir.clear();
    g_overlay_ctx.fonts.set_typeface_dir(
        std::filesystem::path(std::u8string(g_mod_dir.begin(), g_mod_dir.end())) / "menu" / "fonts");
    if (host->data_dir.data && host->data_dir.len > 0u) {
        g_data_dir.assign(reinterpret_cast<const char*>(host->data_dir.data), host->data_dir.len);
    } else if (!g_scripts_dir.empty()) {
        const auto pos = g_scripts_dir.find_last_of("/\\");
        g_data_dir = (pos != std::string::npos) ? g_scripts_dir.substr(0u, pos) : g_scripts_dir;
    } else {
        g_data_dir.clear();
    }
    g_tick_counter.store(0u, std::memory_order_relaxed);
    g_pause_hook_failure_reason.clear();
    const auto cfg_result = load_pengvin_core_config(g_scripts_dir, g_core_config_path, g_trace_config);
    g_core_config = cfg_result.config;
    vise::core::set_game_input_fallback_mode(g_core_config.game_input_fallback);
    g_loaded_plugins.store(0u, std::memory_order_relaxed);
    g_failed_plugins.store(0u, std::memory_order_relaxed);
    g_plugin_input_capture.store(false, std::memory_order_release);
    g_capture_baseline_pending.store(false, std::memory_order_release);
    vise::port::reset_script_tick(g_tick_scheduler, g_core_config.game_tick, g_core_config.tick_hz);
    g_last_logged_hitch_count = 0u;
    g_last_logged_severe_count = 0u;
    g_last_hitch_sample_at = {};
    g_last_hitch_log_at = {};
    g_log_history = std::make_unique<vise::core::LogHistory>();
    g_native_registry = std::make_unique<vise::core::NativeRegistry>();
    g_native_registry->set_host_fallback({
        nullptr,
        native_exists_cb,
        native_resolve_cb,
        native_invoke_cb,
    });

    // The plugins' ImGui context is made at its first frame, with VISE Menu's typeface.
    if (!g_mod_dir.empty())
        g_plugin_imgui.set_font_path(std::filesystem::path(std::u8string(g_mod_dir.begin(), g_mod_dir.end())) /
                                     "menu" / "fonts" / "LiberationSans-Regular.ttf");
    g_plugin_imgui.set_want_text_cb([](bool want) noexcept { pengvin_vise_set_want_text(2u, want); });
    g_want_text_mask.store(0u, std::memory_order_release);
    g_imgui_wants_mouse.store(false, std::memory_order_release);
    g_imgui_keyboard_focus.store(false, std::memory_order_release);
    g_mouse_buttons_down.store(0u, std::memory_order_release);
    g_mouse_buttons_pressed.store(0u, std::memory_order_release);
    g_core = std::make_unique<vise::offline::Core>(vise_log_sink, nullptr, g_core_config.enable_overlay);
    g_core->set_log_history(g_log_history.get());
    g_core->set_native_registry(g_native_registry.get());
    // VISE Menu's update reminder row calls VISE::_SET_UPDATE_REMINDER, which core_dll.cpp registers.
    if (g_native_registry->register_native(vise::core::update_reminder_set_native_hash,
                                           &vise::port::update_reminder::set_native, nullptr,
                                           vise::core::update_reminder_set_native_name) == VISE_OK)
        log_unfiltered(VISE_LOG_INFO, std::string(vise::core::update_reminder_set_native_name) + " ready");
    log_startup_header(cfg_result, g_core_config_path, host);
    // core_dll.cpp's worker_main starts the opt-in QoL worker here (hide_cursor, auto_skip_intro).
    vise::port::qol_start(g_core_config, log_unfiltered);
    // Then its UpdateCheckSession: the one release check behind the "Outdated VISE" watermark.
    {
        const pengvin_host_api_t* const http_host = PENGVIN_VISE_HOST_WITH(http);
        vise::port::update_reminder::start(nullptr, false /* WingVIn brings VISE itself */,
                                           g_core_config.enable_overlay, log_unfiltered);
    }
    // core_dll.cpp's load_profiles_and_maps, with the mod folder as VISE's root.
    std::vector<vise::core::NativeMapParseResult> native_maps;
    if (!g_mod_dir.empty()) {
        try {
            native_maps = load_native_maps(std::filesystem::path(g_mod_dir) / g_core_config.profiles_dir);
        } catch (...) {
            log_unfiltered(VISE_LOG_WARN, "native maps could not be read");
        }
    }

    // vise.ini [dev_bridge]: started before the plugins, as core_dll.cpp's worker does; what it reads
    // from them is handed over below once they are up.
    {
        vise::port::DevBridgeSources sources{};
        sources.log_history = g_log_history.get();
        sources.vise_version = kVisePortVersion;
        sources.data_dir = g_data_dir;
        sources.tick_count = [] { return g_tick_counter.load(std::memory_order_relaxed); };
        sources.core_active = [] { return host_image_matched(g_host); };
        sources.plugin_count = [] { return g_loaded_plugins.load(std::memory_order_relaxed); };
        sources.log = [](vise_log_level_t level, std::string_view text) {
            log_unfiltered(level, std::string(text));
        };
        vise::port::dev_bridge_start(g_core_config, std::move(sources));
    }

    if (host->title_base != 0) {
        g_core->set_target_image(host->title_base, host->title_image_size, host->title_timestamp,
                                 "1.0.2.1");
        g_core->set_hooks_enabled(true);
        // Register multi-float natives missed by pengvin-loader's 24-byte prologue scan
        // (including GRAPHICS::_DRAW_SCRIPT_SPRITE_WITH_UV needed by ui_kit_draw on the phone).
        init_extended_prologue_natives(host->title_base, host->title_image_size);
        // Locate and register VISE::_SET_TEXT_LABEL before installing text_lookup detour.
        (void)init_text_labels(host->title_base, host->title_image_size);
        init_game_ui_runtime(host->title_base, host->title_image_size, scripts_dir);
        // The spawn natives' task-token scans and region caches start over (upstream: on bridge start).
        g_task_bridge.reset(host->title_base, host->title_image_size);
        init_vise_071_natives(host->title_base, host->title_image_size, host->title_timestamp);
        // stop_game_watchdog comes from the vise.ini already loaded into g_core_config above.
        init_profile_natives(host->title_base, host->title_image_size, host->title_timestamp,
                             g_core_config.stop_game_watchdog);
        // Right after the VISE::_WARDROBE natives, for the image they took (core_dll.cpp).
        if (g_core_config.game_ui_text) {
            vise::core::set_native_text_publish([](uint32_t hash, const char* words) noexcept {
                return g_game_ui && vise::core::game_ui_text_override(*g_game_ui, hash, words) == VISE_OK;
            });
        }
        vise::core::game_ui_text_set_redirect(&vise::core::store_redirect_heading);
        vise::port::native_clothing_init(*g_native_registry, host->title_base, host->title_image_size,
                                         g_clothing_native != nullptr, &has_valid_title_thread,
                                         [](bool warn, const char* line) {
                                             log_msg(warn ? VISE_LOG_WARN : VISE_LOG_INFO, line ? line : "");
                                         });
        // VISE v1.1.0 subsystems (ModShopRegistry, VehicleDurability, TimeCycle, WeaponTuning,
        // VehicleFitGuard, PedComponentGuard, VehicleShopEvent, EarlyHookRegistry).
        g_modshop_labels_applied.store(false, std::memory_order_release);
        if (host->title_base != 0u &&
            host->title_timestamp == vise::core::kPsoModShopCoffTimestamp &&
            host->title_image_size >= vise::core::kPsoModShopImageSize) {
            g_v110_subsystems_active.store(true, std::memory_order_release);
            g_early_hooks.set_image(host->title_base, host->title_image_size);
            const std::filesystem::path root_path =
                !g_data_dir.empty() ? std::filesystem::path(g_data_dir) : std::filesystem::path(g_mod_dir);
            const std::filesystem::path early_packages_dir =
                !g_data_dir.empty()
                    ? vise::mod_package::packages_in(std::filesystem::path(g_data_dir))
                    : vise::mod_package::packages_root_for_scripts(root_path, scripts_dir ? scripts_dir : "");
            try {
                auto& modshop = modshop_registry();
                const auto scan = modshop.scan_and_load(root_path, early_packages_dir);
                for (const auto& issue : scan.issues) {
                    log_msg(VISE_LOG_WARN,
                            "modshop manifest skipped ('" + issue.source + "'): " + issue.reason);
                }
                if (scan.loaded_mods > 0u || scan.skipped_duplicates > 0u) {
                    log_msg(VISE_LOG_INFO,
                            "modshop scan: loaded=" + std::to_string(scan.loaded_mods) +
                                ", skipped_duplicates=" + std::to_string(scan.skipped_duplicates));
                }
                std::string modshop_error;
                if (modshop.install_hooks(
                        reinterpret_cast<void*>(static_cast<uintptr_t>(host->title_base)),
                        host->title_image_size, host->title_timestamp, &modshop_error)) {
                    if (modshop.hooks_installed()) {
                        log_msg(VISE_LOG_INFO,
                                "modshop: startup PSO COPY/FIX hooks installed (mods=" +
                                    std::to_string(scan.loaded_mods) + ")");
                    } else {
                        log_msg(VISE_LOG_INFO,
                                std::string("modshop: startup PSO hooks idle (status=") +
                                    modshop.status_string() + ", no declarative mods queued)");
                    }
                } else {
                    log_msg(VISE_LOG_WARN, "modshop: startup PSO hooks inactive: " + modshop_error);
                }

                std::string durability_error;
                if (vise::core::vehicle_durability().attach_game_image(
                        static_cast<uintptr_t>(host->title_base),
                        static_cast<std::size_t>(host->title_image_size),
                        &log_vehicle_durability_fault, &durability_error)) {
                    log_msg(VISE_LOG_INFO,
                            "vehicle durability: 1.0.2.1 sites verified (hooks lazy until opt-in)");
                } else {
                    log_msg(VISE_LOG_WARN, "vehicle durability: inactive: " + durability_error);
                }

                std::string timecycle_error;
                auto& timecycle = vise::core::timecycle_manager();
                if (timecycle.attach_game_image(
                        static_cast<uintptr_t>(host->title_base),
                        static_cast<std::size_t>(host->title_image_size),
                        host->title_timestamp, &log_timecycle_fault, &timecycle_error)) {
                    log_msg(VISE_LOG_INFO,
                            std::string("timecycle: 1.0.2.1 image verified (status=") +
                                timecycle.status_string() + ", hook lazy until opt-in)");
                } else {
                    log_msg(VISE_LOG_WARN, "timecycle: inactive: " + timecycle_error);
                }
                const auto tc_scan = timecycle.scan_and_load(root_path, early_packages_dir);
                for (const auto& issue : tc_scan.issues) {
                    log_msg(VISE_LOG_WARN,
                            "timecycle preset skipped ('" + issue.source + "'): " + issue.reason);
                }
                if (tc_scan.loaded_presets > 0u || tc_scan.skipped_duplicates > 0u ||
                    tc_scan.skipped_disabled > 0u) {
                    log_msg(VISE_LOG_INFO,
                            "timecycle scan: loaded=" + std::to_string(tc_scan.loaded_presets) +
                                ", skipped_duplicates=" + std::to_string(tc_scan.skipped_duplicates) +
                                ", skipped_disabled=" + std::to_string(tc_scan.skipped_disabled));
                }

                const auto weapon_status = vise::core::weapon_tuning().attach_game_image(
                    static_cast<uintptr_t>(host->title_base),
                    static_cast<std::size_t>(host->title_image_size),
                    host->title_timestamp);
                if (weapon_status == VISE_OK) {
                    log_msg(VISE_LOG_INFO, "weapon tuning: 1.0.2.1 catalog bound");
                } else {
                    log_msg(VISE_LOG_WARN,
                            std::string("weapon tuning: inactive: ") + vise_status_name(weapon_status));
                }

                // Vehicle fit guard & IS_PED_ON_FOOT component guard (upstream #510 / bc0a59f).
                const auto code_matches = [&](uint32_t rva, std::span<const uint8_t> bytes) {
                    if (rva >= host->title_image_size || host->title_image_size - rva < bytes.size())
                        return false;
                    std::array<uint8_t, 32> actual{};
                    if (bytes.size() > actual.size())
                        return false;
                    return pengvin_vise_title_code(
                               reinterpret_cast<const void*>(static_cast<uintptr_t>(host->title_base + rva)),
                               actual.data(), bytes.size()) &&
                           std::memcmp(actual.data(), bytes.data(), bytes.size()) == 0;
                };
                constexpr std::array<uint8_t, 23> fit_entry = {
                    0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54, 0x56, 0x57, 0x55, 0x53,
                    0x48, 0x83, 0xEC, 0x78, 0x0F, 0xB6, 0x81, 0xFA, 0x00, 0x00, 0x00};
                std::string refused = "vehicle fit prologue or call mismatch";
                if (code_matches(0x04AAD3A0u, fit_entry) &&
                    code_matches(vise::core::vehicle_fit_call_rva_1021, vise::core::vehicle_fit_call_1021) &&
                    vise::core::install_vehicle_fit_guard(
                        reinterpret_cast<void*>(static_cast<uintptr_t>(
                            host->title_base + vise::core::vehicle_fit_call_rva_1021)),
                        vise::core::vehicle_fit_call_1021, &refused)) {
                    log_msg(VISE_LOG_INFO,
                            "vehicle search guard installed (a vehicle without all its parts counts as one that does not fit)");
                } else {
                    log_msg(VISE_LOG_WARN, "vehicle search guard not installed: " + refused);
                }

                constexpr std::array<uint8_t, 5> predicate_call{0xE8, 0x27, 0x38, 0x57, 0xFD};
                constexpr std::array<uint8_t, 5> component_call{0xE8, 0xB3, 0xC5, 0xC5, 0x02};
                constexpr std::array<uint8_t, 12> component_entry{
                    0x89, 0xC8, 0x25, 0x00, 0x00, 0x3E, 0x00, 0x3D, 0x00, 0x00, 0x06, 0x00};
                constexpr std::array<uint8_t, 18> component_test{
                    0xF6, 0x80, 0xC0, 0x03, 0x00, 0x00, 0x04, 0x75, 0x12,
                    0x89, 0xF0, 0x48, 0x83, 0xC4, 0x28, 0x5F, 0x5E, 0xC3};
                refused = "ped component lookup or test mismatch";
                if (code_matches(0x04BD12C4u, predicate_call) && code_matches(0x04DA10F0u, component_entry) &&
                    code_matches(0x02144B38u, component_call) && code_matches(0x02144B3Du, component_test) &&
                    vise::core::install_ped_component_guard(
                        reinterpret_cast<void*>(static_cast<uintptr_t>(host->title_base + 0x02144B38u)),
                        component_call, &refused)) {
                    log_msg(VISE_LOG_INFO, "IS_PED_ON_FOOT component guard installed");
                } else {
                    log_msg(VISE_LOG_WARN, "IS_PED_ON_FOOT component guard not installed: " + refused);
                }

                vise::core::start_vehicle_shop_event(
                    static_cast<uintptr_t>(host->title_base), host->title_image_size,
                    &has_valid_title_thread, []() noexcept { return g_active_script_thread != 0u; },
                    [](bool warn, const char* line) {
                        log_msg(warn ? VISE_LOG_WARN : VISE_LOG_INFO, line ? line : "");
                    });
            } catch (...) {
                log_msg(VISE_LOG_WARN, "VISE v1.1.0 subsystem initialization threw an exception");
            }
        }
        // After VISE's own natives, which keep their registration; before any plugin starts.
        if (host_image_matched(host)) {
            try {
                register_native_maps(native_maps, host->title_base, host->title_image_size, "1.0.2.1");
            } catch (...) {
                log_unfiltered(VISE_LOG_WARN, "VISE ran out of memory while registering native map handlers");
            }
        }
        // After the watchdog and before Story Flow, which offers its save counter only when this is in.
        init_save_blob();
        // Phone comms, the custom social feed (persisted through the save blob above) and the
        // phone's focus pick (core_dll.cpp), after the game UI and label natives.
        {
            vise::port::PhoneSocialSetup phone_social{};
            phone_social.registry = g_native_registry.get();
            phone_social.labels = g_text_labels_ready ? g_text_labels.get() : nullptr;
            phone_social.game_ui = g_game_ui.get();
            phone_social.ui = g_real_game_ui_api;
            phone_social.image_base = host->title_base;
            phone_social.image_size = host->title_image_size;
            phone_social.image_matched = host_image_matched(host);
            phone_social.log = [](vise_log_level_t level, const char* line) noexcept { log_msg(level, line); };
            vise::port::phone_social_init(phone_social);
        }
        // Before any plugin starts, so each one sees the capability.
        connect_pause_menu();
    }
    native_maps.clear();
    native_maps.shrink_to_fit();

    // Start built-in phone folder event bridge plugin before Luau scripts load
    g_phone_folder_plugin = std::make_unique<vise::offline::Core::Plugin>(*g_core);
    (void)g_phone_folder_plugin->start(phone_folder_plugin_init, phone_folder_plugin_shutdown);

#ifdef _WIN32
    // Run optional ABI 1.11 `vise_plugin_start_early` hooks on Windows `.asi` plugins before
    // built-in vise-textures/vise-vfs/vise-luau scan their asset folders.
    if (host_image_matched(host)) {
        const auto data_plugins = drop_in_plugins_dir();
        const auto mod_plugins =
            !g_mod_dir.empty() ? (std::filesystem::path(g_mod_dir) / g_core_config.plugins_dir)
                               : std::filesystem::path{};
        try {
            start_early_native_plugins(data_plugins, mod_plugins, host);
        } catch (...) {
            log_unfiltered(VISE_LOG_ERROR, "early native plugin start failed");
        }
    }
#endif

    // The built-in vise-console starts only from its mod setting (pengvin_vise_set_console_enabled,
    // called from src/lib.rs once the setting is registered).
    g_console_capture.store(false, std::memory_order_release);
    g_console_focus_held.store(false, std::memory_order_release);

    // Start built-in vise-textures plugin (mods/textures/*.dgtex)
    g_textures_plugin = std::make_unique<vise::offline::Core::Plugin>(*g_core);
    const auto tex_st = g_textures_plugin->start(vise_textures_plugin_init, vise_textures_plugin_shutdown);
    if (tex_st != VISE_OK) {
        g_core->log(VISE_LOG_WARN,
                    std::string("VISE vise-textures init returned: ") + vise_status_name(tex_st));
        g_textures_plugin.reset();
    }

    // Start built-in vise-luau runtime plugin
    vise::luau::set_host_key_fn(&pengvin_host_key_down);
    vise::luau::set_host_pad_fn(&pengvin_host_pad_poll);
    {
        static vise::luau::HostAudioBackend s_audio_backend{};
        s_audio_backend.ctx = const_cast<pengvin_host_api_t*>(host);
        s_audio_backend.clip_play_pcm = [](void* ctx, uint32_t slot, uint32_t rate, uint16_t channels,
                                           const float* samples, size_t count, float gain) noexcept -> bool {
            const auto* h = static_cast<const pengvin_host_api_t*>(ctx);
            return h && h->audio.clip_play_pcm &&
                   h->audio.clip_play_pcm(h->audio.ctx, slot, rate, channels, samples, count, gain);
        };
        s_audio_backend.clip_stop = [](void* ctx, uint32_t slot) noexcept {
            const auto* h = static_cast<const pengvin_host_api_t*>(ctx);
            if (h && h->audio.clip_stop)
                h->audio.clip_stop(h->audio.ctx, slot);
        };
        // 3D sounds and engine loops are mixed in VISE (spatial_audio.cpp) into one host
        // stream; without every stream call they cannot play, and say so once here.
        const auto& a = host->audio;
        if (a.stream_open && a.stream_write && a.stream_queued && a.stream_close) {
            s_audio_backend.stream_open = [](void* ctx, uint32_t rate, uint16_t channels, float gain) noexcept -> uint32_t {
                const auto* h = static_cast<const pengvin_host_api_t*>(ctx);
                return h->audio.stream_open(h->audio.ctx, rate, channels, gain);
            };
            s_audio_backend.stream_write = [](void* ctx, uint32_t handle, const float* samples, size_t count) noexcept -> size_t {
                const auto* h = static_cast<const pengvin_host_api_t*>(ctx);
                return h->audio.stream_write(h->audio.ctx, handle, samples, count);
            };
            s_audio_backend.stream_queued = [](void* ctx, uint32_t handle) noexcept -> size_t {
                const auto* h = static_cast<const pengvin_host_api_t*>(ctx);
                return h->audio.stream_queued(h->audio.ctx, handle);
            };
            s_audio_backend.stream_close = [](void* ctx, uint32_t handle) noexcept {
                const auto* h = static_cast<const pengvin_host_api_t*>(ctx);
                h->audio.stream_close(h->audio.ctx, handle);
            };
        } else {
            log_msg(VISE_LOG_WARN, "vise.audio: the host has no audio stream calls; play_at and engine loops "
                                   "are unavailable");
        }
        s_audio_backend.log_warn = [](const char* message) noexcept { log_msg(VISE_LOG_WARN, message); };
        vise::luau::set_host_audio_backend(&s_audio_backend);
    }
    if (host->title_base != 0 && host->title_timestamp == 0x6AF783D4u) {
        // 1.0.2.1 simulation/HUD frame counter (MISC::GET_FRAME_COUNT) and draw-state RVAs.
        g_real_frame_ptr = reinterpret_cast<const volatile uint32_t*>(
            static_cast<uintptr_t>(host->title_base + 0x0ABBEF44u));
        g_draw_order_handler_ptr =
            reinterpret_cast<void*>(static_cast<uintptr_t>(host->title_base + 0x03C15F20u));
        g_set_rt_handler_ptr =
            reinterpret_cast<void*>(static_cast<uintptr_t>(host->title_base + 0x044C3F40u));
    }
    if (host->memory_ext.register_script_observer && g_sprite_handler_ptr && g_real_frame_ptr) {
        g_script_observer_handle = host->memory_ext.register_script_observer(
            host->memory_ext.ctx, &script_observer_tick, 0u);
    }
    if (host->memory_ext.register_script_observer) {
        g_stand_in = {};
        g_pause_hold = {};
        g_stand_in_observer_handle =
            host->memory_ext.register_script_observer(host->memory_ext.ctx, &stand_in_tick, 0u);
    }
    // Story Flow walks the title's heap by its memory regions (mod ABI 1.6); without them it is
    // left out, as before.
    const bool story_build = host->title_base != 0u && host->title_timestamp == 0x6AF783D4u;
    if (story_build && !PENGVIN_VISE_HOST_WITH(regions)) {
        log_msg(VISE_LOG_WARN, "Story Flow unavailable: this PengVIn has no memory regions for mods (mod ABI 1.6)");
    } else if (story_build && g_native_registry) {
        // Made before the observer exists: story_observer_tick reads it from the script thread.
        g_story_observer_filter.reset();
        g_story_flow = std::make_unique<vise::core::StoryFlow>();
        if (host->memory_ext.register_script_observer) {
            g_story_observer_handle = host->memory_ext.register_script_observer(
                host->memory_ext.ctx, &story_observer_tick, 0u);
        }
        g_story_flow->install(static_cast<uintptr_t>(host->title_base), *g_native_registry,
                              g_story_observer_handle != 0u, [](bool warn, const char* message) {
                                  log_msg(warn ? VISE_LOG_WARN : VISE_LOG_INFO, message ? message : "");
                              });
        init_story_save_hold();
    }
    // core_dll.cpp builds the weapon bridge with the natives and locates it on 1.0.2.1, before
    // the plugins load.
    vise::port::weapon_register_platform_init(
        host->title_base, host->title_image_size,
        host->title_base != 0u && host->title_timestamp == 0x6AF783D4u, g_game_ui.get(),
        [](vise_log_level_t level, std::string_view message) noexcept { log_msg(level, message); });
    g_luau_plugin = std::make_unique<vise::offline::Core::Plugin>(*g_core);
    const auto luau_st = g_luau_plugin->start(vise_luau_plugin_init, vise_luau_plugin_shutdown);
    if (luau_st == VISE_OK) {
        g_loaded_plugins.fetch_add(1u, std::memory_order_relaxed);
        if (host->title_base && host->title_timestamp == 0x6AF783D4u) {
            g_pose_bridge.locate(host->title_base, host->title_image_size);
            g_shop_bridge.locate(host->title_base, host->title_image_size);
            g_item_bridge.locate(host->title_base, host->title_image_size, g_text_labels.get());
            if (vise_luau_set_anim_pose_bridge(g_pose_bridge.api()) != VISE_OK)
                log_msg(VISE_LOG_WARN, "Luau pose bridge unavailable");
            if (vise_luau_set_shop_bridge(g_shop_bridge.api()) != VISE_OK)
                log_msg(VISE_LOG_WARN, "Luau shop bridge unavailable");
            if (vise_luau_set_item_catalog_bridge(g_item_bridge.api()) != VISE_OK)
                log_msg(VISE_LOG_WARN, "Luau item bridge unavailable");
            if (g_ped_spawn_native)
                g_ped_spawn_native->interceptor = &g_spawn_interceptor;
            if (g_tracked_spawn_native)
                g_tracked_spawn_native->interceptor = &g_spawn_interceptor;
            if (g_vehicle_create_native)
                g_vehicle_create_native->interceptor = &g_spawn_interceptor;
            if (g_native_registry) {
                g_pose_weapon_natives_state = std::make_unique<vise::core::PoseWeaponNativesState>();
                g_pose_weapon_natives_state->thread_ready = &has_valid_title_thread;
                g_pose_weapon_natives_state->disabled.store(false, std::memory_order_release);
                if (g_pose_bridge.ready()) {
                    g_pose_weapon_natives_state->pose_api = g_pose_bridge.api_ext();
                    g_pose_weapon_natives_state->count_ped_overrides = &AnimPoseBridge::c_count_ped_overrides;
                    g_pose_weapon_natives_state->count_ped_overrides_user = &g_pose_bridge;
                    if (vise::core::register_ped_bone_pose_natives(
                            *g_native_registry, *g_pose_weapon_natives_state) == VISE_OK) {
                        log_msg(VISE_LOG_INFO, "VISE::_PED_BONE_* pose natives ready");
                    } else {
                        log_msg(VISE_LOG_WARN, "VISE::_PED_BONE_* pose natives could not be registered");
                    }
                }
                const bool weapon_globals_fit =
                    host->title_image_size > vise::core::kWeaponDbBaseRva + sizeof(uintptr_t) &&
                    host->title_image_size > vise::core::kWeaponCatalogRva + sizeof(uintptr_t) &&
                    host->title_image_size > vise::core::kWeaponCatalogVtableRva + sizeof(uintptr_t);
                if (weapon_globals_fit) {
                    g_pose_weapon_natives_state->db_base_ptr_addr =
                        static_cast<uintptr_t>(host->title_base + vise::core::kWeaponDbBaseRva);
                    g_pose_weapon_natives_state->weapon_catalog_ptr_addr =
                        static_cast<uintptr_t>(host->title_base + vise::core::kWeaponCatalogRva);
                    g_pose_weapon_natives_state->expected_vtable_addr =
                        static_cast<uintptr_t>(host->title_base + vise::core::kWeaponCatalogVtableRva);
                    g_pose_weapon_natives_state->expected_type_tag = vise::core::kWeaponCatalogTypeTag;
                    if (vise::core::register_weapon_info_natives(
                            *g_native_registry, *g_pose_weapon_natives_state) == VISE_OK) {
                        log_msg(VISE_LOG_INFO, "VISE::_WEAPON_INFO_* natives ready");
                    } else {
                        log_msg(VISE_LOG_WARN, "VISE::_WEAPON_INFO_* natives could not be registered");
                    }
                }
            }
            g_spawn_interceptor.set_event_sink(
                [](void* core, std::string_view name, std::string_view payload) noexcept {
                    (void)static_cast<vise::offline::Core*>(core)->emit_event(
                        name, payload, VISE_EVENT_EMIT_DEFERRED);
                }, nullptr, g_core.get());
            g_spawn_interceptor.set_game_hook_installer(&install_spawn_hooks, nullptr);
            if (vise_luau_set_spawn_bridge(g_spawn_interceptor.api()) != VISE_OK)
                log_msg(VISE_LOG_WARN, "Luau spawn bridge unavailable");
        }
        vise::port::weapon_register_platform_bind_luau(); // after the item catalog, as upstream
        vise_luau_set_ui_bridge(&g_luau_ui_bridge);
        if (g_game_ui_api) {
            const auto gui_st = vise_luau_set_gameui_bridge(g_game_ui_api);
            if (gui_st == VISE_OK) {
                g_core->log(VISE_LOG_INFO,
                            std::string("Luau game UI bridge bound (available=") +
                                (g_game_ui_api->available != 0u ? "yes" : "no") + ")");
            } else {
                g_core->log(VISE_LOG_WARN,
                            std::string("Luau game UI bridge bind returned: ") +
                                vise_status_name(gui_st));
            }
        }
        if (scripts_dir && *scripts_dir) {
            if (g_core_config.enable_luau_watch) {
                vise_str_view_t dir_sv{scripts_dir, std::strlen(scripts_dir)};
                if (vise_luau_watch_directory(dir_sv) == VISE_OK) {
                    g_luau_watching.store(true, std::memory_order_release);
                }
            } else {
                // As on Windows: the directory watch is what loads scripts, so none load.
                g_core->log(VISE_LOG_INFO,
                            "enable_luau_watch = false in vise.ini: no Luau scripts are loaded from '" +
                                std::string(scripts_dir) + "'");
            }
        }
        g_core->log(VISE_LOG_INFO, "VISE native host + Luau 0.748 runtime ready");
    } else {
        g_core->log(VISE_LOG_WARN,
                    std::string("VISE vise-luau init returned: ") + vise_status_name(luau_st));
    }

    // Native VISE Settings pause menu backend (core_dll.cpp 0.9.9).
    connect_vise_settings();

    // The ViceHook compatibility bridge, preloaded before any ViceHook plugin (core_dll.cpp).
    g_scene_pins = {};
    g_scene_releases.store(0u, std::memory_order_release);
    g_scene_count.store(0u, std::memory_order_release);
    constexpr std::array<uint8_t, 26> kSceneSiteBytes{
        0x8B, 0x3D, 0x64, 0x73, 0x26, 0x08, 0x48, 0x85, 0xFF, 0x74, 0x39,
        0x48, 0x8B, 0x0D, 0x5C, 0x73, 0x26, 0x08, 0x31, 0xC0, 0x89, 0xFA, 0x4C, 0x8B, 0x04, 0xC1};
    const bool vh_pins_verified =
        g_ped_spawn_native && g_ped_spawn_native->pin_task && g_ped_spawn_native->unpin_task;
    bool vh_methods_verified = false;
    if (host_image_matched(host) && host->title_image_size >= kSceneMethodsRva + sizeof(uintptr_t)) {
        std::array<uint8_t, kSceneSiteBytes.size()> live_scene{};
        if (pengvin_vise_title_code(reinterpret_cast<const void*>(static_cast<uintptr_t>(host->title_base + 0x0165D4DAu)),
                                    live_scene.data(), live_scene.size()) &&
            live_scene == kSceneSiteBytes) {
            vh_methods_verified = true;
        }
    }
    vise::port::vicehook::StartInfo vh_info{};
    vh_info.core = g_core.get();
    vh_info.game_ui = g_game_ui.get();
    vh_info.anim_pose = g_pose_bridge.ready() ? g_pose_bridge.api() : nullptr;
    vh_info.ini_dir = std::filesystem::path(g_data_dir);
    vh_info.pins_verified = vh_pins_verified;
    vh_info.methods_verified = vh_methods_verified;
    if (vh_pins_verified && vh_methods_verified) {
        vh_info.scene_pin = &pin_scene;
        vh_info.scene_target = &scene_pin_target;
        vh_info.scene_release = &release_scene_pin;
    }
    vise::port::vicehook::start(vh_info);

    // Built-in VISE Menu, as vise-menu.asi ships with VISE on Windows. After Luau, so the menu's
    // Luau page bridge has a runtime behind it.
    g_menu_plugin = std::make_unique<vise::offline::Core::Plugin>(*g_core);
    const auto menu_st = g_menu_plugin->start(vise_menu_plugin_init, vise_menu_plugin_shutdown);
    if (menu_st != VISE_OK) {
        g_core->log(VISE_LOG_WARN, std::string("VISE Menu init returned: ") + vise_status_name(menu_st));
        g_menu_plugin.reset();
    }

    // Built-in vise-vfs, as vise-vfs.asi ships enabled with VISE on Windows: mods/<mount>/ loose
    // overrides and mods/stream/ streaming assets under the mod folder. After VISE Menu, so its
    // submenu attaches at once.
    g_vfs_plugin = std::make_unique<vise::offline::Core::Plugin>(*g_core);
    const auto vfs_st = g_vfs_plugin->start(vise_vfs_plugin_init, vise_vfs_plugin_shutdown);
    if (vfs_st == VISE_OK) {
        g_loaded_plugins.fetch_add(1u, std::memory_order_relaxed);
    } else {
        g_core->log(VISE_LOG_WARN, std::string("VISE vise-vfs init returned: ") + vise_status_name(vfs_st));
        g_vfs_plugin.reset();
    }

    // Native plugins (`plugins/*.asi` on Windows, `plugins/*.so` on Linux), after VISE's built-in
    // plugins. On Windows, the mods folder itself is the primary drop-in folder (surviving VISE updates)
    // and `<mod_dir>/plugins` is scanned as a secondary fallback.
    if (host_image_matched(host) && (!g_data_dir.empty() || !g_mod_dir.empty())) {
        std::size_t ext_loaded = 0u;
        {
            std::scoped_lock dispatch_lock(g_dispatch_mutex);
            try {
#ifdef _WIN32
                const auto drop_in = drop_in_plugins_dir();
                const auto primary_plugins =
                    !drop_in.empty() ? drop_in : (std::filesystem::path(g_mod_dir) / g_core_config.plugins_dir);
                const auto secondary_plugins =
                    (!drop_in.empty() && !g_mod_dir.empty())
                        ? (std::filesystem::path(g_mod_dir) / g_core_config.plugins_dir)
                        : std::filesystem::path{};
                ext_loaded = load_native_plugins(primary_plugins, secondary_plugins);
#else
                if (!g_mod_dir.empty())
                    ext_loaded = load_native_plugins(std::filesystem::path(g_mod_dir) / g_core_config.plugins_dir);
#endif
            } catch (...) {
                log_unfiltered(VISE_LOG_ERROR, "native plugin directory load failed");
            }
        }
#ifdef _WIN32
        if (ext_loaded > 0u) {
            // Plugins like ViceGarageBoats may write `.dgtex` / VFS files during init.
            (void)vise_textures_plugin_reload();
            vise_vfs_request_rescan();
        }
#else
        (void)ext_loaded;
#endif
    }

    // The DevBridge's view of the session (core_dll.cpp finds these exports in vise-luau.asi and vise-menu.asi).
    {
        vise::port::DevBridgeSession session{};
        session.build = host_image_matched(host) ? "1.0.2.1" : "unmatched";
        session.perf = [] { return g_core->perf_budget(); };
        session.plugins = [] { return dev_bridge_plugins(); };
        if (luau_st == VISE_OK) {
            session.luau_list_scripts = &vise_luau_dev_list_scripts;
            session.luau_reload = &vise_luau_dev_reload;
            session.luau_eval = &vise_luau_dev_eval;
            // No dispatch lock: /v1/health has to answer while a script tick is stuck. The plugin
            // lives until after dev_bridge_stop.
            session.luau_faulted = [] { return g_luau_plugin && g_luau_plugin->faulted(); };
            session.luau_status = [](vise::port::DevBridgeLuauStatus& out) {
                vise_luau_dev_status_v1_t status{};
                status.size = sizeof(status);
                if (vise_luau_dev_status(&status) != VISE_OK)
                    return false;
                out.eval_active = status.eval_active != 0u;
                out.eval_queued = status.eval_queued;
                out.eval_stalled = status.eval_stalled != 0u;
                out.script_tick_stalled = status.script_tick_stalled != 0u;
                out.eval_elapsed_ms = status.eval_elapsed_ms;
                out.script_tick_age_ms = status.script_tick_age_ms;
                return true;
            };
        }
        if (g_menu_plugin) {
            session.menu_state = &vise_menu_dev_state;
            session.menu_action = &vise_menu_dev_action;
        }
        vise::port::dev_bridge_set_session(std::move(session));
    }

    // vise.ini [tracer] (read with the config above). Off: no tracer exists until a plugin asks for the
    // bridge. After VISE's own natives are registered, so their names are in the tracer.
    if (g_trace_config.enabled) {
        if (ensure_native_tracer()) {
            log_msg(VISE_LOG_INFO,
                    "native tracer enabled (file=" +
                        (g_data_dir.empty() ? std::string("none: PengVIn gave no data dir")
                                            : (std::filesystem::path(g_data_dir) / g_trace_config.file).string()) +
                        "); only calls made by mods are traced, PengVIn has no game script-dispatch hook");
        } else {
            log_msg(VISE_LOG_WARN, "native tracer could not be created");
        }
    }
    return true;
}

void pengvin_vise_register_plugin(const char* name, uintptr_t init_ptr,
                                  uintptr_t shutdown_ptr) noexcept
{
    if (!name || !*name || init_ptr == 0) return;
    {
        std::scoped_lock lock(g_children_mutex);
        for (const auto& c : g_children) {
            if (c->name == name) return;
        }
        auto child = std::make_unique<ChildPlugin>();
        child->name = name;
        child->init_fn = reinterpret_cast<vise_plugin_entry_fn>(init_ptr);
        child->shutdown_fn = reinterpret_cast<vise_plugin_shutdown_fn>(shutdown_ptr);
        g_children.push_back(std::move(child));
    }
    std::scoped_lock dispatch_lock(g_dispatch_mutex);
    start_pending_children();
}

// A folder of Windows plugins (.asi): another PengVIn mod's, or the player's `own`. The next tick loads them, on the
// script thread.
void pengvin_vise_register_native_folder(const char* name, const char* dir, bool own) noexcept
{
    if (!name || !*name || !dir || !*dir)
        return;
    try {
        std::filesystem::path folder(std::u8string(reinterpret_cast<const char8_t*>(dir)));
        std::scoped_lock lock(g_native_folders_mutex);
        for (const auto& known : g_native_folders) {
            if (known.name == name && known.dir == folder)
                return;
        }
        g_native_folders.push_back({name, std::move(folder), own});
        g_native_folders_pending.store(true, std::memory_order_release);
    } catch (...) {
    }
}

// Called from src/lib.rs after another mod's .dgtex files were staged into mods/textures. vise-textures scanned
// that folder in pengvin_vise_init, before other mods registered, so without this it would stay in standby.
// The plugin reads the folder again itself, under its own lock: any thread may call, inside a tick or out of
// one, any number of times. Does nothing before pengvin_vise_init and after pengvin_vise_shutdown.
bool vise_textures_request_rescan() noexcept { return vise_textures_plugin_reload(); }

void pengvin_vise_register_shvi_plugin(const char* name, const char* dir, uintptr_t load_ptr,
                                       uintptr_t unload_ptr) noexcept
{
    if (!name || !*name || load_ptr == 0) return;
    {
        std::scoped_lock lock(g_children_mutex);
        for (const auto& c : g_children) {
            if (c->name == name) return;
        }
        auto child = std::make_unique<ChildPlugin>();
        child->name = name;
        if (dir && *dir)
            child->plugin_dir = std::filesystem::path(dir);
        child->shvi_load_fn = reinterpret_cast<shvi_plugin_load_fn>(load_ptr);
        child->shvi_unload_fn = reinterpret_cast<shvi_plugin_unload_fn>(unload_ptr);
        g_children.push_back(std::move(child));
    }
    std::scoped_lock dispatch_lock(g_dispatch_mutex);
    start_pending_children();
}

// Whether scripts and plugins wait because the game is paused (pause_hold.hpp). Once per tick, on the script thread.
static bool game_is_paused() noexcept
{
    uint64_t timer[4] = {};
    if (!g_game_ui || !g_host || !g_host->natives.invoke ||
        !g_host->natives.invoke(vise::natives::MISC::GET_GAME_TIMER, nullptr, 0, timer, 4)) {
        g_pause_hold = {};
        return false;
    }
    return g_pause_hold.update(vise::core::game_ui_pause_menu_open(*g_game_ui), static_cast<int32_t>(timer[0]));
}

// VISE's work of one frame, in the script that runs now. Without `scripts`, those of the plugins and mods wait.
static void run_tick(uint32_t frame, bool scripts) noexcept
{
    uintptr_t script_thread = 0u;
    if (g_host && g_host->natives.script_thread) {
        script_thread = g_host->natives.script_thread();
        if (script_thread != 0u)
            g_elected_thread_ptr = script_thread;
    }
    if (auto* menu = vise_menu::active_pengvin_overlay())
        menu->tick();
    const uint32_t real_frame = g_real_frame_ptr ? *g_real_frame_ptr : frame;
    vise::core::sprite_budget_roll(real_frame);
    bool dispatched = false;
    g_last_loader_frame = frame;
    g_in_non_default_rt = false;
    g_tick_sprites.clear();

    const uint64_t tick_no = g_tick_counter.fetch_add(1u, std::memory_order_relaxed) + 1u;
    if (g_ui_capture.load(std::memory_order_acquire)) {
        // The overlay turns this off itself; the check is for when it stops being drawn.
        const uint64_t seen = g_overlay_seen_tick.load(std::memory_order_acquire);
        if (!g_overlay_open.load(std::memory_order_acquire) ||
            (tick_no > seen && tick_no - seen > kUiCaptureMaxSilentTicks)) {
            set_ui_capture(false);
        } else if (g_host && g_host->input.block_title) {
            g_host->input.block_title(g_host->input.ctx, PENGVIN_BLOCK_MOUSE);
        }
    }
    if ((g_console_capture.load(std::memory_order_acquire) || g_ui_text_edit.load(std::memory_order_acquire) ||
         g_imgui_keyboard_focus.load(std::memory_order_acquire)) &&
        g_host && g_host->input.block_title) {
        g_host->input.block_title(g_host->input.ctx, PENGVIN_BLOCK_KEYBOARD);
    }
    const uint64_t overlay_seen = g_overlay_seen_tick.load(std::memory_order_acquire);
    const bool overlay_alive = !(tick_no > overlay_seen && tick_no - overlay_seen > kUiCaptureMaxSilentTicks);
    g_pause_overlay_alive.store(overlay_alive, std::memory_order_release);
    if (g_core && g_core->pause_plugins_open() && overlay_alive && g_host && g_host->input.block_title) {
        g_host->input.block_title(g_host->input.ctx,
                                  PENGVIN_BLOCK_KEYBOARD | PENGVIN_BLOCK_PAD_NAV | PENGVIN_BLOCK_MOUSE);
    }
    {
        std::scoped_lock dispatch_lock(g_dispatch_mutex);
        start_pending_children();
        load_native_folders();
        vise::port::vicehook::start_pending();
    }
    check_plugin_input_capture();
    if (g_game_ui) {
        vise::core::game_ui_game_thread_tick(*g_game_ui);
        bool dirty = false;
        {
            std::scoped_lock lock(g_phone_folder.mutex);
            dirty = g_phone_folder.sync_dirty;
        }
        if (dirty) {
            sync_folder_home_tile();
        }
    }
    if (g_text_labels_ready && g_text_labels) {
        if (!g_modshop_labels_applied.load(std::memory_order_acquire) && has_valid_title_thread()) {
            modshop_registry().apply_labels(*g_text_labels);
            g_modshop_labels_applied.store(true, std::memory_order_release);
        }
        vise::core::keep_text_labels(*g_text_labels, std::chrono::steady_clock::now());
    }
    if (g_object_spawn_native) {
        vise::core::collect_object_tasks(*g_object_spawn_native);
    }
    if (g_ped_spawn_native)
        vise::core::collect_ped_tasks(*g_ped_spawn_native);
    if (g_item_give_native)
        vise::core::collect_item_tasks(*g_item_give_native);
    if (g_tracked_spawn_native)
        vise::core::collect_tracked_spawns(*g_tracked_spawn_native);
    if (g_story_flow)
        g_story_flow->sample_mission_flag();
    if (g_host && g_host->natives.invoke && g_default_rt_id < 0) {
        uint64_t rt_ret[4] = {};
        if (g_host->natives.invoke(0x92C93F43E72CA7D7ull, nullptr, 0, rt_ret, 4)) {
            g_default_rt_id = static_cast<int32_t>(rt_ret[0]);
        }
    }
    if (g_host && g_host->natives.invoke && g_default_rt_id >= 0) {
        uint64_t rt_arg = static_cast<uint64_t>(static_cast<uint32_t>(g_default_rt_id));
        uint64_t rt_ret[4] = {};
        (void)g_host->natives.invoke(0xD72A98A81AAF321Eull, &rt_arg, 1, rt_ret, 4);
    }
    if (g_core) {
        std::scoped_lock dispatch_lock(g_dispatch_mutex);
        // Upstream's scheduler (core_dll.cpp script-thread hook): real elapsed dt, fixed cadence for
        // game_tick = fixed. PengVIn's own frame dt is not used, as Windows does not have one either.
        const auto now = std::chrono::steady_clock::now();
        const bool paused = game_is_paused();
        double tick_dt = paused ? 0.0 : vise::port::next_script_tick(g_tick_scheduler, now);
        if (!scripts)
            tick_dt = 0.0; // as a tick that is not due: scripts and plugins wait
        if (paused)
            g_saved_hud_sprites.clear(); // not to be drawn again over the pause menu
        show_title_tls_to_plugins();
        serve_native_plugins(now);
        g_active_script_thread = script_thread;
        collect_scene_pins();
        if (tick_dt > 0.0) {
            warm_script_task_tokens(script_thread);
            g_core->dispatch(tick_dt);
            dispatched = true;
        }
        vise::port::vicehook::after_dispatch();
        g_active_script_thread = 0u;
        log_perf_hitches(now);
        replay_held_story_saves();
        // core_dll.cpp's order, under the same dispatch lock and on the ticks that dispatch: items,
        // the weapon bridge (run_weapon_bridge_tick), then the store.
        if (tick_dt > 0.0) {
            vise::port::native_items_keep();
            vise::port::weapon_register_platform_tick();
            vise::port::native_store_keep();
            try {
                const std::string visit = vise::core::take_vehicle_shop_event(
                    g_core->has_event_subscription(vise::core::kVehicleShopEvent));
                if (!visit.empty())
                    (void)g_core->emit_event(vise::core::kVehicleShopEvent, visit, VISE_EVENT_EMIT_DEFERRED);
            } catch (...) {
            }
        }
    }
    // A tick without a dispatch (game_tick = fixed, not due yet) recorded nothing, which does not mean that the
    // HUD is gone: its frame gets the saved sprites again.
    const vise::port::HudTickEnd hud_end =
        vise::port::end_hud_tick({real_frame, g_last_tick_real_frame, g_replayed_real_frame, g_saved_real_frame,
                                  dispatched, !g_saved_hud_sprites.empty()});
    if (vise::port::replay_is_missed_frame(hud_end, g_tick_scheduler.every_frame))
        ++g_replay_missed_count;
    switch (hud_end) {
    case vise::port::HudTickEnd::save:
        g_saved_hud_sprites = g_tick_sprites;
        g_saved_real_frame = real_frame;
        break;
    case vise::port::HudTickEnd::replay:
        g_replayed_real_frame = real_frame;
        replay_saved_hud_sprites_now();
        break;
    case vise::port::HudTickEnd::nothing:
        break;
    }
    g_last_tick_real_frame = real_frame;
    if (tick_no % 600u == 0u && g_replay_missed_count > 0u) {
        log_msg(VISE_LOG_INFO,
                "hud sprite replay: kept HUD solid across " +
                    std::to_string(g_replay_missed_count) + " missed simulation frame(s) in last 600 ticks");
        g_replay_missed_count = 0u;
    }
    for (auto& k : g_host_key_latched)
        k.store(false, std::memory_order_release);
}

// The number of the script that a thread of the title runs, 0 for none. The story's scripts share one thread, so the
// thread does not tell them apart. (WingVIn's script hook reads the same two places on 1.0.2.1.)
static uint32_t script_id(uintptr_t thread) noexcept
{
    const uintptr_t instance = thread ? *reinterpret_cast<const uintptr_t*>(thread + 0x8u) : 0u;
    return instance ? *reinterpret_cast<const uint32_t*>(instance + 0x348u) : 0u;
}

// Whether the loader gave VISE its first turn. It waits for a script that runs steadily, seconds after the first ones
// ran, and the player's body is made in between. VISE on Windows starts in the first script that will do, and mods
// count on being there by then.
static bool g_first_turn_given = false;     // script thread
static uint32_t g_turns_before = 0u;        // script thread: those taken until then
static uint32_t g_turn_before_frame = 0u;

void pengvin_vise_tick(uint32_t frame, double, bool) noexcept
{
    if (!g_first_turn_given) {
        g_first_turn_given = true;
        log_msg(VISE_LOG_INFO, "scripts: " + std::to_string(g_turns_before) + " ticks before the loader's first");
        if (g_turns_before != 0u && g_turn_before_frame == frame)
            return;
    }
    using Turn = vise::port::ScriptStandIn::Turn;
    static uint32_t waited = 0u;
    // (Test) VISE_TEST_STAND_IN=1: the elected script counts as one that the title does not find.
    static const bool never = std::getenv("VISE_TEST_STAND_IN") != nullptr;
    if (never && g_host && g_host->natives.script_thread)
        g_test_not_found = script_id(g_host->natives.script_thread());
    const Turn turn = g_stand_in.elected(frame, !never && title_finds_script());
    if (turn == Turn::wait) {
        if (waited++ == 0u)
            log_msg(VISE_LOG_INFO, "scripts wait: the game does not know the script they run in");
    } else if (waited != 0u) {
        log_msg(VISE_LOG_INFO, "scripts go on after " + std::to_string(waited) + " ticks" +
                                   (turn == Turn::elsewhere ? ", in another script of the game" : ""));
        waited = 0u;
    }
    if (turn != Turn::elsewhere)
        run_tick(frame, turn == Turn::run);
}

// Called for each script of the title, before the elected one's tick.
static bool stand_in_tick(uintptr_t, uintptr_t thread, uint32_t frame) noexcept
{
    if (!g_first_turn_given) {
        if ((g_turns_before == 0u || g_turn_before_frame != frame) && script_id(thread) != 0u &&
            title_finds_script()) {
            g_turn_before_frame = frame;
            ++g_turns_before;
            run_tick(frame, true);
        }
        return true;
    }
    if (g_stand_in.active()) {
        const uintptr_t script = script_id(thread);
        if (script != g_test_not_found && g_stand_in.any(frame, script, &title_finds_script))
            run_tick(frame, true);
    }
    return g_stand_in.active();
}

// For VISE Menu's platform layer (vise_menu_platform.cpp).
const pengvin_host_api_t* pengvin_vise_host() noexcept
{
    return g_host;
}

// vise_menu_get_ext_v1, which native plugins look up on libvise.so (vise-menu.asi on Windows).
const void* pengvin_vise_menu_extension() noexcept
{
    return vise_menu_get_ext_v1_impl();
}

// VISE's PengVIn hotkey. With VISE Menu running it opens and closes the menu, as Insert does on
// Windows when vise-menu.asi is loaded; without it, the plugin and script windows (Windows:
// the core overlay's own Insert toggle).
void pengvin_vise_toggle_menu() noexcept
{
    if (auto* menu = vise_menu::active_pengvin_overlay())
        menu->request_toggle();
    else
        pengvin_vise_toggle_overlay();
}

void pengvin_vise_overlay(const pengvin_overlay_t* surface) noexcept
{
    if (!surface || !g_core) return;
    vise::port::dev_bridge_note_overlay_frame();
    // Uploads first, while nothing has been drawn: a newly stored game atlas, a rebuilt script font atlas.
    upload_game_atlas(*surface);
    g_overlay_ctx.fonts.begin_frame(surface);
    HudDrawState hud_state{surface, 0u};
    vise_draw_api_v1 draw{};
    draw.size = sizeof(vise_draw_api_v1);
    draw.ctx = &hud_state;
    draw.viewport_width = surface->width;
    draw.viewport_height = surface->height;
    draw.draw_rect = hud_draw_rect;
    draw.draw_rect_outline = hud_draw_rect_outline;
    draw.draw_line = hud_draw_line;
    draw.draw_text = hud_draw_text;
    draw.measure_text = hud_measure_text;
    draw.draw_text_px = hud_draw_text_px;
    draw.measure_text_px = hud_measure_text_px;
    draw.draw_rect_gradient = hud_draw_rect_gradient;
    draw.push_clip_rect = hud_push_clip_rect;
    draw.pop_clip_rect = hud_pop_clip_rect;
    draw.create_canvas = hud_create_canvas;
    draw.update_canvas = hud_update_canvas;
    draw.draw_canvas = hud_draw_canvas;
    draw.destroy_canvas = hud_destroy_canvas;
    // PengVIn has no DX12 BC7 backdrop upload. Request the upstream gradient fallback.
    draw.draw_game_backdrop = [](void*, uint32_t, float, float, float, float,
                                 float, float, float, float) -> int32_t { return 0; };
    const vise::offline::Core::HudCallbackScope scope{&hud_state, hud_scope_save, hud_scope_restore};
    // core_dll.cpp's HUD pass draws the "Outdated VISE" watermark first, open menu or not.
    vise::port::update_reminder::draw_watermark(vise::core::update_reminder_state(), draw);
    if (g_core->pause_plugins_child_active() || g_core->pause_plugins_transition_mask_active())
        g_core->render_pause_plugins_backdrop(draw);
    vise::port::vicehook::set_hud_surface(surface);
    g_overlay_ctx.hud_surface = surface;
    g_overlay_ctx.hud_clip_depth = &hud_state.clip_depth;
    g_overlay_ctx.frame_thread.store(std::this_thread::get_id(), std::memory_order_release);
    g_core->dispatch_hud(&draw, &scope);
    g_overlay_ctx.frame_thread.store(std::thread::id{}, std::memory_order_release);
    g_overlay_ctx.hud_clip_depth = nullptr;
    g_overlay_ctx.hud_surface = nullptr;
    vise::port::vicehook::set_hud_surface(nullptr);
    if (g_core->pause_plugins_open() || g_core->pause_plugins_native_return_armed()) {
        const auto now_ms = static_cast<uint64_t>(
            std::chrono::duration_cast<std::chrono::milliseconds>(
                std::chrono::steady_clock::now().time_since_epoch())
                .count());
        if (g_game_ui && g_core->pause_plugins_native_return_armed())
            g_core->tick_pause_plugins_native_return(
                vise::core::game_ui_any_settings_page_active(*g_game_ui), now_ms);
        if (g_core->pause_plugins_open())
            g_core->render_pause_plugins(draw, sample_pengvin_pause_input(surface), now_ms);
    }

    // With VISE Menu running, plugin and script windows open and close with the menu, as the
    // menu's vise_core_set_menu_open call does on Windows.
    auto* menu = vise_menu::active_pengvin_overlay();
    if (menu) {
        const bool menu_open = menu->menu_open();
        if (g_overlay_open.exchange(menu_open, std::memory_order_acq_rel) != menu_open) {
            g_core->set_menu_open(menu_open);
            if (!menu_open)
                set_ui_capture(false);
        }
    }
    const bool open = g_overlay_open.load(std::memory_order_acquire);
    if (!open) {
        // Closed: the plugins' ImGui windows lose focus and give up typed text.
        g_plugin_imgui.on_overlay_closed();
        g_imgui_wants_mouse.store(false, std::memory_order_release);
        g_imgui_keyboard_focus.store(false, std::memory_order_release);
    }
    g_overlay_seen_tick.store(g_tick_counter.load(std::memory_order_relaxed), std::memory_order_release);
    g_pause_overlay_alive.store(true, std::memory_order_release);
    vise::port::UiPointer pointer{};
    const bool captured = open && g_ui_capture.load(std::memory_order_acquire);
    // The overlay covers the whole window: with pointer_view the pointer counts over the black bars too,
    // as the cursor over a Windows window does.
    const pengvin_host_api_t* const view_host = captured ? PENGVIN_VISE_HOST_WITH(input_more) : nullptr;
    pengvin_pointer_view_t view{};
    view.size = sizeof(view);
    if (view_host) {
        pointer.valid = view_host->input_more.pointer_view(view_host->input_more.ctx, &view) &&
                        (view.flags & PENGVIN_POINTER_IN_WINDOW) != 0u;
        pointer.x = view.x * surface->width;
        pointer.y = view.y * surface->height;
    } else if (captured && g_host && g_host->input.pointer_pos) {
        pointer.valid = g_host->input.pointer_pos(&pointer.x, &pointer.y);
    }
    if (!view_host && pointer.valid && g_host->memory_ext.output_size) {
        uint32_t output_w = 0u, output_h = 0u;
        g_host->memory_ext.output_size(g_host->memory_ext.ctx, &output_w, &output_h);
        vise::port::output_to_overlay(pointer, static_cast<float>(output_w), static_cast<float>(output_h),
                                      surface->width, surface->height);
    }
    pointer.pressed = g_mouse_pressed.exchange(false, std::memory_order_acq_rel);
    pointer.down = g_mouse_down.load(std::memory_order_acquire);
    const float wheel = static_cast<float>(g_mouse_wheel.exchange(0, std::memory_order_acq_rel));
    pointer.wheel = std::fabs(wheel) >= 60.0f ? wheel / 120.0f : wheel;
    vise::port::PluginImGuiMouse imgui_mouse{};
    imgui_mouse.valid = pointer.valid;
    imgui_mouse.x = pointer.x;
    imgui_mouse.y = pointer.y;
    imgui_mouse.buttons_down = g_mouse_buttons_down.load(std::memory_order_acquire);
    imgui_mouse.buttons_pressed = g_mouse_buttons_pressed.exchange(0u, std::memory_order_acq_rel);
    imgui_mouse.wheel = pointer.wheel;
    // A click or wheel over a plugin ImGui window is that window's, not also the recorded windows' under it.
    vise::port::UiPointer overlay_pointer = pointer;
    if (g_imgui_wants_mouse.load(std::memory_order_acquire)) {
        overlay_pointer.valid = false;
        overlay_pointer.pressed = false;
        overlay_pointer.down = false;
        overlay_pointer.wheel = 0.0f;
    }
    const uint32_t nav_bits = g_ui_nav_keys.exchange(0u, std::memory_order_acq_rel);
    vise::port::UiKeys ui_keys{};
    ui_keys.tab       = (nav_bits & kUiNavTab) != 0u;
    ui_keys.shift_tab = (nav_bits & kUiNavShiftTab) != 0u;
    ui_keys.up        = (nav_bits & kUiNavUp) != 0u;
    ui_keys.down      = (nav_bits & kUiNavDown) != 0u;
    ui_keys.left      = (nav_bits & kUiNavLeft) != 0u;
    ui_keys.right     = (nav_bits & kUiNavRight) != 0u;
    ui_keys.enter     = (nav_bits & kUiNavEnter) != 0u;
    ui_keys.space     = (nav_bits & kUiNavSpace) != 0u;
    ui_keys.escape     = (nav_bits & kUiNavEscape) != 0u;
    ui_keys.home       = (nav_bits & kUiNavHome) != 0u;
    ui_keys.end        = (nav_bits & kUiNavEnd) != 0u;
    ui_keys.del        = (nav_bits & kUiNavDelete) != 0u;
    ui_keys.select_all = (nav_bits & kUiNavSelectAll) != 0u;
    if (captured && g_host && g_host->input.is_key_down) {
        const auto held = [](uint8_t any, uint8_t left, uint8_t right) {
            return g_host->input.is_key_down(any) || g_host->input.is_key_down(left) ||
                   g_host->input.is_key_down(right);
        };
        ui_keys.ctrl  = held(0x11u, 0xA2u, 0xA3u); // VK_CONTROL, VK_LCONTROL, VK_RCONTROL
        ui_keys.shift = held(0x10u, 0xA0u, 0xA1u); // VK_SHIFT, VK_LSHIFT, VK_RSHIFT
        ui_keys.alt   = held(0x12u, 0xA4u, 0xA5u); // VK_MENU, VK_LMENU, VK_RMENU
    }
    const pengvin_input_ext_api_t* text_input = host_text_input();
    if (text_input && g_ui_text_edit.load(std::memory_order_acquire))
        ui_keys.typed_count = text_input->drain_typed(text_input->ctx, ui_keys.typed.data(), ui_keys.typed.size());
    g_overlay_ctx.ui.set_text_input(text_input != nullptr);
    // From here to end_frame, script and plugin UI draws are recorded and then drawn in window stacking order.
    g_overlay_ctx.surface = g_overlay_ctx.ui.begin_frame(surface, overlay_pointer, captured, ui_keys);
    g_overlay_ctx.frame_thread.store(std::this_thread::get_id(), std::memory_order_release);
    bool tabs_skipped = false;
    vise::port::PluginImGuiFrameResult imgui_res{};
    if (open && g_core->ui_count() > 0u) {
        // Plugins' settings tabs, one below the other in a window of their own. Skipped for a frame while the
        // script thread is in Core.
        std::unique_lock dispatch_lock(g_dispatch_mutex, std::try_to_lock);
        tabs_skipped = !dispatch_lock.owns_lock();
        auto& ui = g_overlay_ctx.ui;
        if (!tabs_skipped) {
            // The plugins' ImGui frame spans their tabs. It takes no typed text while VISE Menu's filter
            // or a script slider's text field has it.
            const bool others_want_text = (g_want_text_mask.load(std::memory_order_acquire) & (1u | 4u)) != 0u;
            const bool imgui_active =
                g_plugin_imgui.begin_frame(*surface, imgui_mouse, captured, g_host, others_want_text);
            if (ui.begin_window("VISE plugins##vise_tabs", 60.0f, 60.0f, 440.0f, 520.0f, 0u)) {
                (void)g_core->dispatch_ui(
                    [](void* user, vise_str_view_t name) noexcept {
                        auto& tabs = *static_cast<vise::port::OverlayUi*>(user);
                        tabs.unwind(1u); // a tab that faulted may have left its own window open
                        g_plugin_imgui.recover_tab_state(); // and its ImGui stack unbalanced
                        tabs.separator();
                        tabs.text(std::string_view(name.data ? name.data : "", name.data ? name.len : 0u));
                    },
                    &ui);
            }
            ui.unwind(0u);
            if (imgui_active)
                imgui_res = g_plugin_imgui.end_frame_collect();
        }
    }
    if (g_luau_plugin) {
        vise_luau_dispatch_ui(open ? 1 : 0);
    }
    // Pushes a script left open end with the frame, like the Windows overlay's after its HUD pass.
    g_overlay_ctx.fonts.end_frame();
    const bool overlay_wants_pointer = g_overlay_ctx.ui.end_frame();
    // The plugins' ImGui windows, over the recorded windows and under VISE Menu.
    g_plugin_imgui.draw_to_surface(*surface);
    g_overlay_ctx.frame_thread.store(std::thread::id{}, std::memory_order_release);
    g_overlay_ctx.surface = nullptr;
    // A frame whose tabs were skipped keeps the ImGui focus it had.
    if (!open || !tabs_skipped) {
        g_imgui_wants_mouse.store(open && imgui_res.wants_mouse, std::memory_order_release);
        g_imgui_keyboard_focus.store(open && (imgui_res.wants_keyboard || imgui_res.wants_text),
                                     std::memory_order_release);
    }
    const bool imgui_keyboard = g_imgui_keyboard_focus.load(std::memory_order_acquire);
    const bool overlay_keyboard = g_overlay_ctx.ui.keyboard_focus();
    const bool keyboard = overlay_keyboard || imgui_keyboard;
    if (g_ui_keyboard_focus.exchange(overlay_keyboard, std::memory_order_acq_rel) != overlay_keyboard &&
        !overlay_keyboard)
        g_ui_nav_keys.store(0u, std::memory_order_release);
    const bool wants_pointer = overlay_wants_pointer || imgui_res.has_interactive_window || imgui_res.wants_mouse;
    // A slider's text field wants PengVIn's typed text while it is open (want-text bit 4).
    const bool text_edit = g_overlay_ctx.ui.text_editing();
    if (g_ui_text_edit.exchange(text_edit, std::memory_order_acq_rel) != text_edit && text_input) {
        pengvin_vise_set_want_text(4u, text_edit);
        if (text_edit) {
            uint32_t discard[32];
            while (text_input->drain_typed(text_input->ctx, discard, std::size(discard)) == std::size(discard)) {
            }
        }
    }
    if (menu)
        menu->set_script_text_input(text_edit);
    // A frame whose tabs were skipped says nothing about what they want.
    if (!open || wants_pointer || !tabs_skipped)
        set_ui_capture(wants_pointer && g_overlay_open.load(std::memory_order_acquire));
    // VISE Menu draws last, over plugin and script windows, and leaves the navigation keys to a script or
    // plugin ImGui window the player clicked into (an ImGui window takes every key).
    if (menu) {
        menu->set_script_window_keyboard(keyboard);
        menu->set_text_capture(imgui_keyboard);
        menu->render(*surface);
    }
}

bool pengvin_vise_on_key(uint8_t vk, bool down, uint16_t repeats, uint8_t modifiers) noexcept
{
    vise::port::qol_note_key(vk); // the QoL worker's keyboard activity
    if (g_core && g_pause_overlay_alive.load(std::memory_order_acquire) &&
        g_core->capture_pause_input(vk, down && repeats == 0u, 0))
        return true;
    bool ui_took = false;
    bool imgui_took = false;
    if (g_imgui_keyboard_focus.load(std::memory_order_acquire)) {
        // A plugin ImGui window the player clicked into takes every key, and plugins' key handlers get none.
        g_plugin_imgui.push_key(vk, down, modifiers);
        ui_took = true;
        imgui_took = true;
    } else if (!down && g_overlay_open.load(std::memory_order_acquire)) {
        // Key-ups still reach ImGui while the overlay is open, so a key that ended its text field
        // (Enter, Escape) or a held modifier never stays down there.
        g_plugin_imgui.push_key(vk, false, modifiers);
    }
    // Navigation keys go to the script window the player clicked into, and only there.
    if (!imgui_took && g_ui_keyboard_focus.load(std::memory_order_acquire)) {
        uint32_t bit = 0u;
        switch (vk) {
        case 0x09u: bit = (modifiers & PENGVIN_MOD_SHIFT) ? kUiNavShiftTab : kUiNavTab; break; // VK_TAB
        case 0x26u: bit = kUiNavUp; break;    // VK_UP
        case 0x28u: bit = kUiNavDown; break;  // VK_DOWN
        case 0x25u: bit = kUiNavLeft; break;  // VK_LEFT
        case 0x27u: bit = kUiNavRight; break; // VK_RIGHT
        case 0x0Du: bit = kUiNavEnter; break; // VK_RETURN
        case 0x20u: bit = kUiNavSpace; break; // VK_SPACE
        default: break;
        }
        // A slider's text field takes every key (its characters come as typed text); these are its own.
        const bool text_edit = g_ui_text_edit.load(std::memory_order_acquire);
        if (text_edit) {
            switch (vk) {
            case 0x1Bu: bit = kUiNavEscape; break; // VK_ESCAPE
            case 0x24u: bit = kUiNavHome; break;   // VK_HOME
            case 0x23u: bit = kUiNavEnd; break;    // VK_END
            case 0x2Eu: bit = kUiNavDelete; break; // VK_DELETE
            case 0x41u: // 'A'
                if (modifiers & PENGVIN_MOD_CTRL)
                    bit = kUiNavSelectAll;
                break;
            default: break;
            }
        }
        if (bit != 0u && down)
            g_ui_nav_keys.fetch_or(bit, std::memory_order_acq_rel);
        ui_took = bit != 0u || text_edit;
    }
    if (down)
        g_host_key_latched[vk].store(true, std::memory_order_release);
    // Read before dispatch too: the key that closes the console (Esc, `) is still the console's.
    const bool console_was_open = g_console_capture.load(std::memory_order_acquire);
    // Key-ups still go out, so a key held when the ImGui window took the keyboard is released there too.
    if (g_core && (!imgui_took || !down)) {
        uint32_t mods = VISE_KEY_MOD_NONE;
        if (modifiers & PENGVIN_MOD_SHIFT) mods |= VISE_KEY_MOD_SHIFT;
        if (modifiers & PENGVIN_MOD_CTRL)  mods |= VISE_KEY_MOD_CTRL;
        if (modifiers & PENGVIN_MOD_ALT)   mods |= VISE_KEY_MOD_ALT;
        if (repeats > 0)                   mods |= VISE_KEY_MOD_REPEAT;
        g_core->dispatch_key(vk, down, mods);
    }
    if (ui_took)
        return true;
    if (g_plugin_input_capture.load(std::memory_order_acquire) && capture_swallows_vk(vk))
        return true;
    if (vise::port::vicehook::key_blocked(vk))
        return true;
    return console_was_open || g_console_capture.load(std::memory_order_acquire);
}

void pengvin_vise_shutdown() noexcept
{
    // DevBridge first, before the plugins and Core it reads (core_dll.cpp).
    vise::port::dev_bridge_stop();
    if (g_stand_in_observer_handle != 0u && g_host && g_host->memory_ext.unregister_script_observer) {
        (void)g_host->memory_ext.unregister_script_observer(g_host->memory_ext.ctx, g_stand_in_observer_handle);
        g_stand_in_observer_handle = 0u;
    }
    // Story Flow's tick first: the host returns from unregister once no call of it runs.
    if (g_story_observer_handle != 0u && g_host && g_host->memory_ext.unregister_script_observer) {
        (void)g_host->memory_ext.unregister_script_observer(g_host->memory_ext.ctx, g_story_observer_handle);
        g_story_observer_handle = 0u;
    }
    g_story_observer_filter.reset();
    // As upstream's trace session end: no story save is held from here on.
    stop_story_save_hold();
    // As core_dll.cpp: no script tick runs any more; before the plugins go.
    vise::port::native_clothing_shutdown();
    // Remove early plugin hooks before unloading native plugin DSOs so no live hook can
    // still point into a plugin being unloaded.
    g_early_hooks.clear_and_remove_all();
    // Its plugins, then the bridge, as core_dll.cpp unwinds them. While their code is still there: it calls their unload
    // functions (order from ReVISE d1c1cf2).
    vise::port::vicehook::shutdown();
    // Loaded last, so unloaded first (unload_all goes in reverse load order on Windows too).
    unload_native_plugins();
    if (g_v110_subsystems_active.exchange(false, std::memory_order_acq_rel)) {
        modshop_registry().uninstall_hooks_keep_trampoline();
        vise::core::vehicle_durability().shutdown();
        vise::core::timecycle_manager().shutdown();
        vise::core::weapon_tuning().shutdown();
    }
    g_modshop_labels_applied.store(false, std::memory_order_release);
    // Before VISE Menu: vise-vfs takes its submenu out of it.
    if (g_vfs_plugin) {
        g_vfs_plugin->stop();
        g_vfs_plugin.reset();
    }
    if (g_menu_plugin) {
        g_menu_plugin->stop();
        g_menu_plugin.reset();
    }
    g_phone_field_gate.store(0u, std::memory_order_release);
    g_overlay_open.store(false, std::memory_order_release);
    if (g_ui_text_edit.exchange(false, std::memory_order_acq_rel))
        pengvin_vise_set_want_text(4u, false);
    g_luau_watching.store(false, std::memory_order_release);
    g_plugin_input_capture.store(false, std::memory_order_release);
    g_capture_baseline_pending.store(false, std::memory_order_release);
    g_loaded_plugins.store(0u, std::memory_order_release);
    g_failed_plugins.store(0u, std::memory_order_release);
    set_ui_capture(false);
    if (g_script_observer_handle != 0u && g_host && g_host->memory_ext.unregister_script_observer) {
        g_host->memory_ext.unregister_script_observer(g_host->memory_ext.ctx, g_script_observer_handle);
        g_script_observer_handle = 0u;
    }
    g_real_frame_ptr = nullptr;
    g_elected_thread_ptr = 0u;
    g_default_rt_id = -1;
    g_in_non_default_rt = false;
    g_cur_draw_order = 4;
    g_last_loader_frame = 0u;
    g_last_tick_real_frame = 0u;
    g_replayed_real_frame = 0u;
    g_saved_real_frame = 0u;
    g_obs_real_frame = 0u;
    g_obs_other_threads = 0u;
    g_replay_missed_count = 0u;
    g_saved_hud_sprites.clear();
    g_tick_sprites.clear();
    g_sprite_handler_ptr = nullptr;
    g_draw_order_handler_ptr = nullptr;
    g_set_rt_handler_ptr = nullptr;
    vise::luau::set_host_key_fn(nullptr);
    vise::luau::set_host_pad_fn(nullptr);
    vise::luau::clear_vk_overrides();
    {
        std::scoped_lock lock(g_children_mutex);
        for (auto& c : g_children) {
            if (c->session) c->session->stop();
        }
        g_children.clear();
    }
    // Restore live weather/wind/clock and weapon overrides before unbinding the weapon bridge
    // and before setting disabled flags (matches upstream core_dll.cpp teardown order).
    if (g_weather_wind_native)
        g_weather_wind_native->restore_all_overrides();
    if (g_pose_weapon_natives_state)
        g_pose_weapon_natives_state->restore_all_weapon_overrides();
    // Upstream unbinds the weapon bridge and puts the title's catalogs back before the item
    // catalog, while vise-luau is still loaded.
    vise::port::weapon_register_platform_shutdown();
    if (g_luau_plugin) {
        vise_luau_set_anim_pose_bridge(nullptr);
        vise_luau_set_shop_bridge(nullptr);
        vise_luau_set_item_catalog_bridge(nullptr);
        vise_luau_set_spawn_bridge(nullptr);
        vise_luau_set_gameui_bridge(nullptr);
        vise_luau_set_ui_bridge(nullptr);
        g_luau_plugin->stop();
        g_luau_plugin.reset();
    }
    // Audio goes after the Luau plugin, which unloads its scripts and then calls
    // spatial_shutdown itself. Clearing the backend stops anything still left (the
    // feeder, the stream) before the host calls are forgotten.
    vise::luau::set_host_audio_backend(nullptr);
    g_pose_bridge.shutdown();
    g_shop_bridge.shutdown();
    g_item_bridge.shutdown();
    g_spawn_interceptor.set_game_hook_installer(nullptr, nullptr);
    g_spawn_interceptor.set_event_sink(nullptr, nullptr, nullptr);
    g_spawn_interceptor.clear_all();
    g_spawn_interceptor.set_game_hooks_active(false, false);
    for (size_t i = 0; i < g_spawn_sites.size(); ++i) {
        if (auto* site = g_spawn_sites[i].load(std::memory_order_acquire))
            remove_site_detour(site);
        g_spawn_faulted[i].store(false, std::memory_order_release);
    }
    if (g_console_plugin) {
        g_console_plugin->stop();
        g_console_plugin.reset();
    }
    pengvin_vise_set_console_capture(0); // Also hands back the host input focus if it is held.
    if (g_textures_plugin) {
        g_textures_plugin->stop();
        g_textures_plugin.reset();
    }
    if (g_phone_folder_plugin) {
        g_phone_folder_plugin->stop();
        g_phone_folder_plugin.reset();
    }
    // After the plugins, which take their own pause rows out, and before what both sides point at.
    if (g_game_ui)
        vise::core::game_ui_set_pause_callbacks(*g_game_ui, nullptr, nullptr, nullptr, nullptr);
    if (g_game_ui && g_vise_settings_state.native_page_id) {
        vise::core::game_ui_set_settings_page_change_callback(*g_game_ui, nullptr, nullptr);
        auto& api = g_game_ui->api;
        (void)api.settings_page_destroy(api.ctx, g_vise_settings_state.native_page_id);
        g_vise_settings_state.native_page_id = 0u;
    }
    if (g_core) {
        g_core->set_vise_settings_backend(nullptr);
        g_core->set_pause_menu_backend(nullptr);
    }
    vise::core::set_native_text_publish(nullptr);
    vise::core::game_ui_text_set_redirect(nullptr);
    if (g_ped_spawn_native)
        g_ped_spawn_native->stopping.store(true, std::memory_order_release);
    if (g_item_give_native)
        g_item_give_native->stopping.store(true, std::memory_order_release);
    if (g_object_spawn_native)
        g_object_spawn_native->stopping.store(true, std::memory_order_release);
    if (g_tracked_spawn_native && has_valid_title_thread())
        vise::core::release_all_tracked_spawns(*g_tracked_spawn_native);
    if (g_tracked_spawn_native)
        g_tracked_spawn_native->stopping.store(true, std::memory_order_release);
    if (g_vehicle_part_params_native)
        g_vehicle_part_params_native->disabled.store(true, std::memory_order_release);
    if (g_vehicle_handling_native)
        g_vehicle_handling_native->disabled.store(true, std::memory_order_release);
    if (g_vehicle_cosmetics_native)
        g_vehicle_cosmetics_native->disabled.store(true, std::memory_order_release);
    if (g_entity_pools_native)
        g_entity_pools_native->disabled.store(true, std::memory_order_release);
    if (g_weather_wind_native)
        g_weather_wind_native->disabled.store(true, std::memory_order_release);
    if (g_law_natives_state)
        g_law_natives_state->disabled.store(true, std::memory_order_release);
    if (g_door_natives_state)
        g_door_natives_state->disabled.store(true, std::memory_order_release);
    if (g_pose_weapon_natives_state)
        g_pose_weapon_natives_state->disabled.store(true, std::memory_order_release);
    if (g_scene_count.load(std::memory_order_acquire) != 0u && has_valid_title_thread() &&
        g_host && g_host->natives.script_thread) {
        const uintptr_t prev_thread = g_active_script_thread;
        g_active_script_thread = g_host->natives.script_thread();
        collect_scene_pins();
        g_active_script_thread = prev_thread;
    }
    {
        // PengVIn's ModRuntime::shutdown stops ticks before mod shutdown, so any remaining pins
        // cannot be drained off the title thread and are dropped cleanly as the process exits.
        std::scoped_lock dispatch_lock(g_dispatch_mutex);
        g_scene_pins = {};
        g_scene_releases.store(0u, std::memory_order_release);
        g_scene_count.store(0u, std::memory_order_release);
    }
    ProfileNatives::remove_timecycle();
    g_game_ui_api = nullptr;
    g_native_game_ui_api = nullptr;
    g_real_game_ui_api = nullptr;
    // The game thread gives back the phone's sounds, tasks and notifications, the texture sets and the map
    // rows' pictures, while its tick still runs. On the title's own thread game_ui_shutdown does it below.
    if (g_game_ui && !has_valid_title_thread() &&
        !vise::core::game_ui_release_on_game_thread(*g_game_ui, std::chrono::milliseconds(500)))
        log_msg(VISE_LOG_WARN, "game ui: phone, texture set or map row picture cleanup incomplete");
    // Unpublish first so the detours pass calls to the title (upstream core_dll.cpp). The map call
    // sites are staged patches that stay for the session (PengVIn never unloads a mod library and has
    // no call to unstage a patch); their detours pass through once these have stopped.
    const bool map_rows_drained = vise::core::game_ui_map_rows_stop();
    const bool sprites_drained = vise::core::game_ui_map_sprites_stop();
    const bool map_drained = vise::core::game_ui_map_stop();
    const bool phone_flow_drained = vise::core::game_ui_phone_flow_stop();
    const bool map_calls_drained = map_rows_drained && sprites_drained && map_drained && phone_flow_drained;
    if (!map_calls_drained)
        log_msg(VISE_LOG_WARN,
                std::string("game ui: staged detour call still running (rows=") +
                    (map_rows_drained ? "1" : "0") + " sprites=" + (sprites_drained ? "1" : "0") +
                    " styles=" + (map_drained ? "1" : "0") +
                    " phone_flow=" + (phone_flow_drained ? "1" : "0") +
                    "); the game ui runtime is left allocated until the game exits");
    remove_page_hooks_since(0u);
    for (auto it = g_game_ui_hooks.rbegin(); it != g_game_ui_hooks.rend(); ++it) {
        remove_site_detour(*it);
    }
    g_game_ui_hooks.clear();
    vise::port::phone_social_stop_ui();
    // core_dll.cpp stops the QoL worker here: after the map hooks, before game_ui_shutdown.
    vise::port::qol_stop();
    if (g_game_ui) {
        vise::core::game_ui_shutdown(*g_game_ui);
        // As upstream's phone comms state dies after game_ui_shutdown: its call screen and labels.
        vise::port::phone_social_shutdown_comms();
        if (map_calls_drained)
            g_game_ui.reset();
        else
            (void)g_game_ui.release(); // A running detour call may still read it.
    }
    g_core_config = vise::core::CoreConfig{};
    g_core_config_path.clear();
    g_tick_scheduler = vise::core::ScriptTickScheduler{};
    g_task_bridge.reset(0u, 0u);
    g_pause_hook_failure_reason.clear();
    // No overlay pass comes after shutdown, so the game atlas and script font canvases go through
    // session.canvas_release. Older hosts can destroy canvases only inside a pass: there they stay with
    // PengVIn's overlay; say so.
    std::size_t left_canvases = 0u;
    {
        auto& ga = g_game_atlas_overlay;
        std::scoped_lock lock(ga.mutex);
        ga.pending_rgba.clear();
        ga.pending_rgba.shrink_to_fit();
        ga.pending.store(false, std::memory_order_release);
        ga.failed.store(false, std::memory_order_release);
        ga.width = ga.height = ga.stored_w = ga.stored_h = 0u;
        left_canvases += ga.canvas_id != 0u && !release_canvas_off_frame(ga.canvas_id) ? 1u : 0u;
        ga.canvas_id = ga.canvas_w = ga.canvas_h = 0u;
        ga.failure_logged = false;
    }
    g_overlay_ctx.fonts.clear(nullptr);
    left_canvases += g_overlay_ctx.fonts.undestroyed_canvases();
    left_canvases += g_plugin_imgui.has_live_font_canvas() ? 1u : 0u;
    g_ui_keyboard_focus.store(false, std::memory_order_release);
    g_ui_nav_keys.store(0u, std::memory_order_release);
    if (left_canvases != 0u) {
        log_msg(VISE_LOG_WARN, std::to_string(left_canvases) +
                                   " overlay canvas(es) not destroyed at shutdown: needs a PengVIn host call to "
                                   "destroy canvases outside an overlay pass");
    }
    g_text_labels_ready = false;
    if (g_native_registry) {
        (void)g_native_registry->unregister_native(vise::core::text_label_set_native_hash);
        (void)g_native_registry->unregister_native(vise::core::text_label_clear_native_hash);
        (void)g_native_registry->unregister_native(vise::core::text_label_get_native_hash);
        (void)g_native_registry->unregister_native(vise::core::subtitle_show_native_hash);
        (void)g_native_registry->unregister_native(vise::core::subtitle_clear_native_hash);
        (void)g_native_registry->unregister_native(vise::core::cash_native_hash);
        (void)g_native_registry->unregister_native(vise::core::bank_balance_native_hash);
        (void)g_native_registry->unregister_native(vise::core::lx_bank_native_hash);
        (void)g_native_registry->unregister_native(vise::core::bank_credit_native_hash);
        (void)g_native_registry->unregister_native(vise::core::bank_room_native_hash);
        (void)g_native_registry->unregister_native(vise::core::bank_debit_native_hash);
        (void)g_native_registry->unregister_native(vise::core::object_spawn_native_hash);
        (void)g_native_registry->unregister_native(vise::core::interaction_text_native_hash);
        (void)g_native_registry->unregister_native(vise::core::frag_breaking_native_hash);
        for (const uint64_t hash : {
                 vise::core::ped_spawn_native_hash,
                 vise::core::item_give_native_hash,
                 vise::core::vehicle_create_native_hash,
                 vise::core::hud_hint_native_hash,
                 vise::core::text_message_add_native_hash,
                 vise::core::outfit_collection_load_native_hash,
                 vise::core::outfit_collection_item_native_hash,
                 vise::core::model_outfit_request_native_hash,
                 vise::core::objective_show_native_hash,
                 vise::core::objective_clear_native_hash,
                 vise::core::gps_route_native_hash,
                 vise::core::gps_route_to_blip_native_hash,
                 vise::core::wardrobe_item_count_native_hash,
                 vise::core::wardrobe_get_item_native_hash,
                 vise::core::wardrobe_has_item_native_hash,
                 vise::core::wardrobe_add_item_native_hash,
                 vise::story::mission_active_hash,
                 vise::story::flow_run_hash,
                 vise::story::flow_status_hash,
                 vise::story::save_write_count_hash,
                 vise::story::flow_is_running_hash,
                 vise::story::flow_active_count_hash,
                 vise::story::flow_active_node_hash,
                 vise::story::flow_refresh_hash,
                 vise::story::flow_pass_node_hash,
                 vise::core::update_reminder_set_native_hash,
             }) {
            (void)g_native_registry->unregister_native(hash);
        }
    }
    // core_dll.cpp's UpdateCheckGuard, after the native registry: the release check is cancelled.
    vise::port::update_reminder::stop();
    // The social feed stores what persists while the save blob still watches the saves,
    // and unregisters its natives while g_native_registry is still alive.
    vise::port::phone_social_shutdown();
    // Detach and drop the native registry before destroying the built-in native states it points to.
    if (g_core)
        g_core->set_native_registry(nullptr);
    g_native_registry.reset();
    // Upstream's story_state goes with the worker, after its natives.
    g_story_flow.reset();
    vise::core::save_blob_platform_shutdown();
    g_pose_weapon_natives_state.reset();
    g_door_natives_state.reset();
    g_law_natives_state.reset();
    g_weather_wind_native.reset();
    g_entity_pools_native.reset();
    g_vehicle_cosmetics_native.reset();
    g_vehicle_handling_native.reset();
    g_vehicle_part_params_native.reset();
    g_tracked_spawn_native.reset();
    g_exec_check_image_base.store(0u, std::memory_order_release);
    g_exec_check_image_size.store(0u, std::memory_order_release);
    g_clothing_native.reset();
    g_gps_route_native.reset();
    g_objective_text_native.reset();
    g_model_outfits_native.reset();
    g_outfit_items_native.reset();
    g_outfit_collections_native.reset();
    g_text_messages_native.reset();
    g_hud_hint_native.reset();
    g_vehicle_create_native.reset();
    g_item_give_native.reset();
    g_ped_spawn_native.reset();
    g_frag_breaking_native.reset();
    g_interaction_text_native.reset();
    g_object_spawn_native.reset();
    g_cash_native.reset();
    g_subtitle_native.reset();
    g_scripts_dir.clear();
    g_text_labels.reset();
    g_core.reset();
    // The plugins' ImGui context after every plugin and Core: no register_ui runs any more. Its font
    // canvas is counted above (no overlay pass to destroy it in).
    g_imgui_wants_mouse.store(false, std::memory_order_release);
    g_imgui_keyboard_focus.store(false, std::memory_order_release);
    g_mouse_buttons_down.store(0u, std::memory_order_release);
    g_mouse_buttons_pressed.store(0u, std::memory_order_release);
    g_plugin_imgui.shutdown(nullptr);
    g_plugin_imgui.set_want_text_cb(nullptr);
    g_want_text_mask.store(0u, std::memory_order_release);
    // As core_dll.cpp's TraceSession end. The object stays (see g_native_tracer_owner); the next init
    // configures it again.
    std::unique_lock tracer_lock(g_native_tracer_mutex);
    if (auto* tracer = g_native_tracer.exchange(nullptr, std::memory_order_acq_rel)) {
        tracer->set_enabled(false);
        if (g_trace_config.dump) {
            const uint32_t format = g_trace_config.file.ends_with(".jsonl")
                ? VISE_NATIVE_TRACE_JSONL
                : VISE_NATIVE_TRACE_LOG;
            if (tracer->dump_to_file(nullptr, format) != VISE_OK)
                log_msg(VISE_LOG_WARN, "native tracer: shutdown dump failed");
        }
        tracer->configure({}, {}, nullptr);
    }
    tracer_lock.unlock();
    g_direct_native_hashes.clear();
    g_native_map_names.clear();
    g_trace_config = {};

    g_log_history.reset();
    g_host = nullptr;
}

// vise_core_get_imgui_context (src/lib.rs, port/vise_imgui_port.h): the plugins' ImGui context, only on the
// overlay thread inside their register_ui frame; null elsewhere.
void* pengvin_vise_get_imgui_context() noexcept
{
    return g_plugin_imgui.context_for_current_thread();
}

// vise_core_get_imgui_alloc_funcs: the allocator libvise.so's Dear ImGui uses, for a plugin's own ImGui build.
void pengvin_vise_get_imgui_alloc_funcs(void** out_alloc, void** out_free, void** out_user) noexcept
{
    ImGuiMemAllocFunc alloc_fn = nullptr;
    ImGuiMemFreeFunc free_fn = nullptr;
    void* user_data = nullptr;
    ImGui::GetAllocatorFunctions(&alloc_fn, &free_fn, &user_data);
    if (out_alloc)
        *out_alloc = reinterpret_cast<void*>(alloc_fn);
    if (out_free)
        *out_free = reinterpret_cast<void*>(free_fn);
    if (out_user)
        *out_user = user_data;
}

// vise_core_get_imgui_version: IMGUI_VERSION of libvise.so's Dear ImGui.
const char* pengvin_vise_get_imgui_version() noexcept
{
    return IMGUI_VERSION;
}

// vise_core_get_native_tracer_bridge is exported from src/lib.rs, which calls
// pengvin_vise_get_native_tracer_bridge above.

}  // extern "C"
