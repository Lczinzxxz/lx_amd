#pragma once

// PengVIn port: core_dll.cpp's side of the ViceHook compatibility bridge (ViceHookHostAttachment,
// the vise_vh_compat_services_v1 it fills, and the PluginManager's ViceHook hooks), for the
// bridge built into libvise.so. pengvin_vise.cpp calls these at the matching points.

#include <vise.h>
#include <vise/compat/vicehook_bridge.h>
#include <vise/offline_core.hpp>

#include <pengvin_mod.h>

#include <cstdint>
#include <filesystem>

namespace vise::core {
struct GameUiRuntime;
}

namespace vise::port::vicehook {

struct StartInfo {
    vise::offline::Core* core = nullptr;
    vise::core::GameUiRuntime* game_ui = nullptr;
    const vise_anim_pose_api_v1* anim_pose = nullptr; // null when the pose bridge is not ready
    std::filesystem::path ini_dir; // where ViceHook.ini is read (vise.ini's folder); empty: the mod folder
    bool pins_verified = false;
    bool methods_verified = false;
    int (VISE_CALL *scene_pin)(void*, uintptr_t, vise_vh_scene_v1*) = nullptr;
    uintptr_t (VISE_CALL *scene_target)(void*, uintptr_t) = nullptr;
    void (VISE_CALL *scene_release)(void*, uintptr_t) = nullptr;
};

// Preloads the bridge as a built-in plugin and binds its services, before any ViceHook plugin.
void start(const StartInfo& info) noexcept;
// Tick, with Core's dispatch lock held: attaches ViceHook plugins registered since the last tick.
void start_pending() noexcept;
// Tick, after Core::dispatch, with the dispatch lock held: a requested plugin reload, retired
// native watches, and this frame's title input blocks. Held story saves are core's to replay.
void after_dispatch() noexcept;
// The overlay pass's surface, for the bridge's image draws (null after the pass).
void set_hud_surface(const pengvin_overlay_t* surface) noexcept;
// on_mouse: true when the bridge eats this report (VH_BLOCK_MOUSE).
bool on_mouse(uint8_t buttons, int32_t wheel) noexcept;
// on_key: true when the bridge keeps vk from the title (the overlay's key_blocked on Windows).
bool key_blocked(uint8_t vk) noexcept;
// Unloads the ViceHook plugins, then the bridge.
void shutdown() noexcept;

// Windows native .asi ViceHook plugin hooks for PluginManager.
bool is_live() noexcept;
void record_external_plugin(std::string_view leaf, uint32_t error) noexcept;
void notify_external_on_load(void (*fn)()) noexcept;
void notify_external_before_unload(void* module) noexcept;

} // namespace vise::port::vicehook

extern "C" {
// vise-bridge registration of a ViceHook plugin built as a .so with vicehook_shim.cpp.
void pengvin_vise_register_vicehook_plugin(const char* name, const char* dir, uintptr_t bind_ptr,
                                           uintptr_t attach_ptr, uintptr_t detach_ptr,
                                           uintptr_t on_load_ptr) noexcept;
}
