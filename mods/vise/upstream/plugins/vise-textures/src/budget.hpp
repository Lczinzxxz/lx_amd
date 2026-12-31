#pragma once

#include <cstdint>

namespace vise_textures {

// Largest single .dgtex file.
inline constexpr std::uint64_t kMaxDgtexBytes = 1ull << 30;
// All .dgtex files together. Their data stays in memory while the game runs.
inline constexpr std::uint64_t kMaxDgtexTotalBytes = 2ull << 30;

// Whether a file of `size` bytes still fits after `used` bytes. Compares
// against the remainder so the sum cannot wrap.
constexpr bool fits_dgtex_budget(std::uint64_t used, std::uint64_t size) {
    return size <= kMaxDgtexTotalBytes && used <= kMaxDgtexTotalBytes - size;
}

}  // namespace vise_textures
