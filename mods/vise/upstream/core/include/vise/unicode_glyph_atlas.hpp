#ifndef VISE_UNICODE_GLYPH_ATLAS_HPP
#define VISE_UNICODE_GLYPH_ATLAS_HPP

// Supplemental on-demand Unicode glyph atlas for ui_kit (#439):
// Rasterizes CJK (Traditional & Simplified Chinese, Japanese), Korean Hangul,
// Cyrillic, Greek, and extended Latin characters requested by scripts via
// Draw.need_text() into a packed RGBA8 picture (2048 wide, power-of-two height
// up to 1024) so ui_kit text measurement, ellipsis truncation, line wrapping,
// and sprite drawing work with non-Latin translations.

#include <vise/kit_atlas.hpp>

#include <cstddef>
#include <cstdint>
#include <span>
#include <string>
#include <string_view>
#include <vector>

namespace vise::core {

inline constexpr int32_t unicode_glyph_ref_px = 36;
inline constexpr int32_t unicode_glyph_pad = 2;
inline constexpr uint32_t unicode_glyph_atlas_max_height = 1024u;
inline constexpr std::size_t unicode_glyph_max_codes = 1024u;

struct RasterizedUnicodeGlyph {
    uint32_t code = 0u;
    int32_t w = 0;
    int32_t h = 0;
    int32_t xoff = 0;
    int32_t advance = 0;
    std::vector<uint8_t> alpha; // w * h, row-major, top row first
};

struct UnicodeFontMetrics {
    int32_t size = unicode_glyph_ref_px;
    int32_t line = 44;
    int32_t ascent = 35;
    int32_t descent = 9;
    int32_t pad = unicode_glyph_pad;
    int32_t cap_top = 8;
    int32_t cap = 26;
};

// Optional rasterizer callback for deterministic offline tests.
struct UnicodeGlyphRasterizer {
    void* user = nullptr;
    bool (*metrics)(void* user, UnicodeFontMetrics& out) = nullptr;
    bool (*rasterize)(void* user, uint32_t code, int32_t ref_px, int32_t pad,
                      RasterizedUnicodeGlyph& out) = nullptr;
};

// True when `code` is already covered by the shipped base Latin ui_kit atlas.
[[nodiscard]] bool kit_is_base_latin_code(uint32_t code) noexcept;

// Decodes UTF-8 `text` and merges any printable non-base Unicode codepoints
// into `sorted_codes` (kept sorted and deduplicated, capped at `max_codes`).
// Returns true if at least one new codepoint was added.
bool collect_extra_unicode_codes(std::string_view text,
                                 std::vector<uint32_t>& sorted_codes,
                                 std::size_t max_codes = unicode_glyph_max_codes);

// Builds a packed supplemental KitAtlas (single "plain" font at
// unicode_glyph_ref_px) containing the rasterizable codepoints from `codes`.
// Uses Win32 GDI system fonts on Windows when `custom_rasterizer` is null.
bool build_unicode_glyph_atlas(std::span<const uint32_t> codes,
                               KitAtlas& out,
                               std::string& reason,
                               const UnicodeGlyphRasterizer* custom_rasterizer = nullptr);

} // namespace vise::core

#endif // VISE_UNICODE_GLYPH_ATLAS_HPP
