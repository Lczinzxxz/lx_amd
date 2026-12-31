#pragma once

namespace vise_menu {

// CMake supplies the same release token to the runtime and every plugin.
#define VISE_MENU_TARGET_GAME "1.0.2.1"
inline constexpr char kViseTargetGameBuild[] = VISE_MENU_TARGET_GAME;
struct ViseVersionText {
    const char* badge;
    const char* build;
};

inline constexpr ViseVersionText kViseVersionText{
    "v" VISE_RELEASE_VERSION,
    "vise-menu " VISE_RELEASE_VERSION " (VI " VISE_MENU_TARGET_GAME ")",
};

#undef VISE_MENU_TARGET_GAME

} // namespace vise_menu
