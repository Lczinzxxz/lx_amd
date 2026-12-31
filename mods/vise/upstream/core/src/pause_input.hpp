#pragma once

#include <vise/offline_core.hpp>

#include <cstdint>

namespace vise::core {
offline::Core::PauseInput sample_pause_input(const vise_draw_api_v1& draw,
                                             uint64_t image_base = 0u) noexcept;
}
