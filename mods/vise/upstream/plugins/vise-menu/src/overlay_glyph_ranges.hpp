#pragma once

#include <cstdint>

namespace vise_menu {

// Codepoints the overlay's main font (Segoe UI or Arial) draws, as ImGui takes them: pairs, then 0.
// Everything else goes to the CJK fallback fonts, which lack most accented Latin letters.
inline constexpr std::uint16_t kOverlayPrimaryRanges[] = {
    0x0020, 0x00FF, // Basic Latin + Latin-1 Supplement (es, pt-BR, de, fr accents)
    0x0100, 0x024F, // Latin Extended-A & B (œ, Œ, Ÿ, Central/Eastern European)
    0x0400, 0x052F, // Cyrillic + Cyrillic Supplement (ru)
    0x1E00, 0x1EFF, // Latin Extended Additional (vi)
    0x2010, 0x2027, // General Punctuation (en-dash, em-dash, quotes, bullet, ellipsis)
    0x20AC, 0x20AC, // Euro sign
    0x2190, 0x2199, // Arrows
    0,
};

constexpr bool in_overlay_primary_ranges(std::uint32_t cp) noexcept {
    for (const std::uint16_t* range = kOverlayPrimaryRanges; range[0] != 0u; range += 2) {
        if (cp >= range[0] && cp <= range[1]) {
            return true;
        }
    }
    return false;
}

} // namespace vise_menu
