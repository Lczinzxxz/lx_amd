// Drawing the game's own fonts and button icons from Scaleform GFX files.
//
// The game keeps its fonts as vector outlines in a GFX file (a SWF with a
// "GFX" header). rasterize_font() turns one font's glyphs into 8-bit coverage
// bitmaps at a pixel size, with the same results as
// scripts/ui_kit_swf_font.py: EM square 20480 twips, a 2-pixel pad on every
// side, eight sub-scanlines per pixel row, non-zero winding.
//
// The file comes from the game at run time; nothing from it is stored.

#ifndef VISE_SWF_RASTER_HPP
#define VISE_SWF_RASTER_HPP

#include <cstdint>
#include <span>
#include <string>
#include <string_view>
#include <vector>

namespace vise::swf {

struct GlyphBitmap {
    uint32_t code = 0u;
    int32_t w = 0;
    int32_t h = 0;
    int32_t xoff = 0;    // left edge relative to the pen, in pixels
    int32_t advance = 0; // pen move, in pixels
    std::vector<uint8_t> alpha; // w * h, row-major, top row first
};

struct FontRaster {
    int32_t ascent = 0;
    int32_t descent = 0;
    int32_t line = 0;
    std::vector<GlyphBitmap> glyphs; // in the order of `codes`; absent codes skipped
};

inline constexpr int32_t kPad = 2;
inline constexpr int32_t kMaxPx = 512;

// `font_name` matches exactly first, then without ASCII case. A second font
// with the same name is "name#2", as in the Python tool. Every read is
// bounds-checked: a broken file gives false and a reason, never a crash.
bool rasterize_font(std::span<const uint8_t> file,
                    std::string_view font_name,
                    int32_t px,
                    std::span<const uint32_t> codes,
                    FontRaster& out,
                    std::string& reason);

struct IconBitmap {
    int32_t w = 0;
    int32_t h = 0;
    std::vector<uint8_t> rgba; // straight alpha, row-major, top row first
};

inline constexpr int32_t kMaxIconSide = 4096;

// The names in the file's export table (ExportAssets), in file order.
// Empty when the file cannot be read.
std::vector<std::string> list_exports(std::span<const uint8_t> file);

// One exported sprite or shape drawn at `scale` pixels per twip with `pad`
// empty pixels around it, as scripts/ui_kit_swf_icons.py render() does:
// DefineShape3 solid fills and lines, PlaceObject2/3 matrices and colour
// transforms, nested sprites (first frame), round-joined strokes.
bool render_icon(std::span<const uint8_t> file,
                 std::string_view export_name,
                 double scale,
                 int32_t pad,
                 IconBitmap& out,
                 std::string& reason);

} // namespace vise::swf

#endif // VISE_SWF_RASTER_HPP
