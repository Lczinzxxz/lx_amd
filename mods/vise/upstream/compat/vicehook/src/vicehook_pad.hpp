#pragma once

#include <array>

#include <vicehook/main.h>

namespace vise::compat {

bool read_vicehook_pad(VhPad& pad) noexcept;
// WingVIn: every key's state, read beside the game's frame: Windows can hold such a question for 5 to 46 ms.
// `down` gets what the last look found; a new look starts with each call.
void live_vicehook_keys(std::array<bool, 256>& down) noexcept;
void stop_vicehook_pad() noexcept;
int vicehook_pad_kind() noexcept;
void block_vicehook_pad_navigation(bool block) noexcept;
void set_vicehook_pad_suppress_mask(uint16_t mask) noexcept;

} // namespace vise::compat
