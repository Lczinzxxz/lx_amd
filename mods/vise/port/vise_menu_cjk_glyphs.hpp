// The glyphs the menu's fonts lack (Chinese, and Latin-Extended / Cyrillic past Liberation Sans'
// ImGui range), drawn on demand into one 1024x1024 RGBA canvas. It stands in for the Windows
// overlay's CjkGlyphAtlas (overlay_dx12.cpp), which draws them with GDI from Microsoft YaHei and
// Segoe UI; here stb_truetype draws them from Noto Sans CJK / Source Han Sans (the system's, else
// the subset VISE ships) and Liberation Sans, at the same 28 px with the same packing and metrics.
// Hangul comes from a system font that has it; without one the missing-glyph box is drawn.
#pragma once

#include "menu_ui.hpp"

#include <cstdint>
#include <memory>
#include <unordered_map>
#include <vector>

namespace vise_menu {

class CjkGlyphAtlas {
public:
    static constexpr std::uint32_t kAtlasSize = 1024u;
    static constexpr float kRefFontPx = 28.0f;

    CjkGlyphAtlas();
    ~CjkGlyphAtlas();
    CjkGlyphAtlas(const CjkGlyphAtlas&) = delete;
    CjkGlyphAtlas& operator=(const CjkGlyphAtlas&) = delete;

    bool lookup_or_rasterize(std::uint32_t cp, FallbackGlyphMetrics& out) noexcept;
    static bool lookup_thunk(void* ctx, std::uint32_t cp, FallbackGlyphMetrics& out) noexcept;

    // The pixels changed since the last upload, as x, y, width, height; false when none.
    bool dirty_rect(std::uint32_t& x, std::uint32_t& y, std::uint32_t& w, std::uint32_t& h) const noexcept;
    void mark_uploaded() noexcept;

    std::vector<std::uint8_t> rgba;
    bool dirty = false;

private:
    struct Face;
    // Opened when the first Hangul syllable font_ lacks is asked for; null when no system font has any.
    const Face* korean_face();
    void touch(std::uint32_t x, std::uint32_t y, std::uint32_t w, std::uint32_t h) noexcept;

    std::unique_ptr<Face> font_;       // CJK
    std::unique_ptr<Face> latin_font_; // Latin, Latin-Extended, Cyrillic
    std::unique_ptr<Face> korean_font_;
    bool korean_searched_ = false;
    std::unordered_map<std::uint32_t, FallbackGlyphMetrics> cache_;
    std::uint32_t pen_x_ = 1u;
    std::uint32_t pen_y_ = 1u;
    std::uint32_t shelf_h_ = 0u;
    std::uint32_t dirty_x0_ = kAtlasSize, dirty_y0_ = kAtlasSize, dirty_x1_ = 0u, dirty_y1_ = 0u;
};

} // namespace vise_menu
