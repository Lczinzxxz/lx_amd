// Standalone weapon registration (vise.weapon.register, upstream VISE 0.9.7) on PengVIn: the
// session's WeaponRegisterBridge (weapon_register_bridge.hpp) and its wiring, as core_dll.cpp does
// it. pengvin_vise.cpp calls these in upstream's order:
//   weapon_register_platform_init      before the Luau plugin starts (core_dll.cpp builds the
//                                      bridge and locates it on 1.0.2.1 while offering natives)
//   weapon_register_platform_bind_luau after the Luau plugin started (vise_luau_set_weapon_bridge)
//   weapon_register_platform_tick      script thread, beside keep_text_labels / keep_native_items
//   weapon_register_platform_shutdown  unbinds Luau, then puts the title's catalogs back
#pragma once

#include <vise.h>

#include <cstdint>
#include <string_view>

namespace vise::core {
struct GameUiRuntime;
}

namespace vise::port {

using WeaponPlatformLogFn = void (*)(vise_log_level_t level, std::string_view message) noexcept;

// Builds the bridge. `locate_1021` is upstream's build check (1.0.2.1): only then is the image
// searched; otherwise the bridge is bound but never available, as on Windows. `game_ui` is the
// runtime the labels are served through (may be null: the labels are then not served).
void weapon_register_platform_init(uint64_t image_base, uint32_t image_size, bool locate_1021,
                                   vise::core::GameUiRuntime* game_ui,
                                   WeaponPlatformLogFn log) noexcept;
void weapon_register_platform_bind_luau() noexcept;
void weapon_register_platform_tick() noexcept;
void weapon_register_platform_shutdown() noexcept;

} // namespace vise::port
