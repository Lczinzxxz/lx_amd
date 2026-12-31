#pragma once

#include <shvi/shvi.h>
#include <vise.h>
#include <vise/offline_core.hpp>

#include "compat_overlay.hpp"

#include <atomic>
#include <cstdint>
#include <filesystem>
#include <memory>
#include <mutex>
#include <string>
#include <vector>

namespace vise::compat {

// Clean-room MIT ScriptHook-VI (ABI 1.0 - 1.14) plugin host bridge wired onto
// a dedicated VISE Core::Plugin session.
class ShviPluginBridge {
public:
    ShviPluginBridge(vise::offline::Core& core,
                     std::string plugin_name,
                     std::filesystem::path plugin_dir,
                     shvi_plugin_load_fn load_fn,
                     shvi_plugin_unload_fn unload_fn) noexcept;
    ~ShviPluginBridge() noexcept;

    ShviPluginBridge(const ShviPluginBridge&) = delete;
    ShviPluginBridge& operator=(const ShviPluginBridge&) = delete;

    // Starts the bridged ScriptHook-VI plugin inside `session` so it inherits
    // VISE fault isolation, lifecycle tracking, and automatic cleanup.
    vise_status_t start(vise::offline::Core::Plugin& session) noexcept;

    // Dispatches a D3D12 present notification to callbacks registered via
    // shvi_api::present_register.
    void dispatch_present(const shvi_present_info& info) noexcept;

    uint32_t active_input_block_flags() const noexcept;
    CompatOverlayState::Stats overlay_stats() const noexcept;
    std::vector<CompatOverlayState::DrawCommand> overlay_commands() const;
    std::size_t registered_present_count() const noexcept;

    // Exposes the ABI 1.14 function table populated by this bridge.
    static const shvi_api& api_table() noexcept;

private:
    struct ScriptEntry {
        void* module = nullptr;
        vise_handle_t handle{};
        ShviPluginBridge* bridge = nullptr;
        shvi_script_fn fn = nullptr;
        void* user = nullptr;
    };

    struct TickEntry {
        void* module = nullptr;
        vise_handle_t handle{};
        ShviPluginBridge* bridge = nullptr;
        shvi_tick_fn fn = nullptr;
        void* user = nullptr;
    };

    struct KeyEntry {
        vise_handle_t handle{};
        ShviPluginBridge* bridge = nullptr;
        shvi_keyboard_fn fn = nullptr;
        void* user = nullptr;
    };

    struct PresentEntry {
        shvi_present_fn fn = nullptr;
        void* user = nullptr;
    };

    static ShviPluginBridge* current_bridge() noexcept;
    static vise_status_t VISE_CALL vise_entry_shim(const vise_host_api_v1* host,
                                                   vise_plugin_info_v1* info) noexcept;
    static void VISE_CALL vise_shutdown_shim(const vise_host_api_v1* host) noexcept;
    static void VISE_CALL housekeeping_tick(void* user, double dt_seconds) noexcept;
    static void VISE_CALL hud_draw_thunk(void* user, const vise_draw_api_v1* draw) noexcept;
    static void VISE_CALL script_trampoline(void* user) noexcept;
    static void VISE_CALL tick_trampoline(void* user, double dt_seconds) noexcept;
    static void VISE_CALL key_trampoline(void* user, uint32_t vk_code, int32_t down,
                                         uint32_t modifiers) noexcept;

    // shvi_api C ABI callbacks
    static void api_log(const char* message) noexcept;
    static const char* api_game_name() noexcept;
    static uint32_t api_game_build() noexcept;
    static int api_is_blocked() noexcept;
    static int api_script_register(void* module, shvi_script_fn fn, void* user) noexcept;
    static void api_module_unregister(void* module) noexcept;
    static void api_script_wait(uint32_t ms) noexcept;
    static void api_native_init(uint64_t hash) noexcept;
    static void api_native_push64(uint64_t value) noexcept;
    static uint64_t* api_native_call() noexcept;
    static uint64_t* api_global_ptr(int32_t index) noexcept;
    static int api_keyboard_register(shvi_keyboard_fn fn, void* user) noexcept;
    static int api_tick_register(void* module, shvi_tick_fn fn, void* user) noexcept;
    static int api_world_get_all(uint32_t kind, shvi_entity_ref* out, int max) noexcept;
    static void* api_entity_ptr(const shvi_entity_ref* ref) noexcept;
    static void* api_static_ptr(uint32_t program_hash, uint32_t module_hash,
                                uint32_t field) noexcept;
    static int api_present_register(shvi_present_fn fn, void* user) noexcept;
    static int api_present_unregister(shvi_present_fn fn, void* user) noexcept;
    static int api_native_exists(uint64_t hash) noexcept;
    static int api_script_function_call(uint32_t program_hash, uint32_t code_offset,
                                        const uint64_t* args, uint32_t argc,
                                        uint64_t* ret, uint32_t retc) noexcept;
    static int api_script_object_pin(uint64_t object, uint64_t* pin) noexcept;
    static int api_script_object_unpin(uint64_t pin) noexcept;
    static int api_hud_subtitle_show(const char* text, int32_t duration_ms) noexcept;
    static int api_hud_subtitle_clear() noexcept;
    static int api_hud_help_show(const char* text, int32_t duration_ms, uint64_t* id) noexcept;
    static int api_hud_help_clear(uint64_t id) noexcept;
    static int api_script_context_enter(uint32_t program) noexcept;
    static int api_script_context_leave() noexcept;
    static int api_script_native_task(uint64_t native, uint64_t task_type,
                                      const uint64_t* args, uint32_t argc,
                                      uint64_t* task) noexcept;
    static int api_script_task_is_completed(uint64_t task, int32_t* done) noexcept;
    static int api_script_owner_tick() noexcept;
    static int api_input_block(uint32_t flags) noexcept;
    static int api_notify(const char* utf8, int32_t duration_ms) noexcept;
    static int api_texture_load(void* module, const char* utf8_path, uint32_t* id) noexcept;
    static int api_draw_image(uint32_t id, float x, float y, float w, float h,
                              uint32_t rgba) noexcept;
    static int api_ped_create(uint64_t model, float x, float y, float z, float heading,
                              uint32_t timeout_ms, shvi_entity_ref* out) noexcept;
    static void* api_game_image(size_t* size) noexcept;
    static void* api_game_find(const char* pattern, uint32_t* matches) noexcept;
    static int api_game_call(void* function, uint32_t flags, const uint64_t* args,
                             uint32_t argc, uint64_t* ret) noexcept;
    static int api_game_hook(void* module, void* target, void* detour, void** original) noexcept;
    static int api_game_unhook(void* target) noexcept;

    uint64_t resolve_shvi_hash(uint64_t hash) const noexcept;
    bool has_shvi_hash(uint64_t hash) const noexcept;
    void unregister_all_for_module(void* module) noexcept;
    void register_global() noexcept;
    void unregister_global() noexcept;

    vise::offline::Core& core_;
    std::string plugin_name_;
    std::filesystem::path plugin_dir_;
    shvi_plugin_load_fn load_fn_ = nullptr;
    shvi_plugin_unload_fn unload_fn_ = nullptr;
    const vise_host_api_v1* host_ = nullptr;
    vise_handle_t housekeeping_tick_{};
    vise_handle_t hud_handle_{};
    CompatOverlayState overlay_{};

    mutable std::mutex state_mutex_;
    std::vector<std::unique_ptr<ScriptEntry>> scripts_;
    std::vector<std::unique_ptr<TickEntry>> ticks_;
    std::vector<std::unique_ptr<KeyEntry>> keys_;
    std::vector<PresentEntry> presents_;
    std::atomic<uint32_t> input_block_flags_{0u};
    bool registered_globally_ = false;
};

} // namespace vise::compat
