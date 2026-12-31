// PengVIn port: Linux system/bundled font rasterizer for ui_kit's supplemental Unicode glyph atlas
// (vise/upstream/core/src/unicode_glyph_atlas.cpp).
#pragma once

#include <vise/unicode_glyph_atlas.hpp>

namespace vise::port {

// Returns a process-lifetime UnicodeGlyphRasterizer backed by stb_truetype (ImGui's copy) and
// Linux system / bundled VISE Menu fonts (always non-null; individual rasterize calls return false
// if no font face containing the requested codepoint is available).
const vise::core::UnicodeGlyphRasterizer* unicode_glyph_rasterizer() noexcept;

} // namespace vise::port
