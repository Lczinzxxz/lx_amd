#pragma once

#include <vicehook/main.h>
#include <vise/compat/vicehook_bridge.h>

namespace vise::compat {

int make_scene(const vise_vh_compat_services_v1& services, HMODULE owner,
               uint32_t scene, const float* origin) noexcept;
void drop_scenes(HMODULE owner) noexcept;

} // namespace vise::compat
