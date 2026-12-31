// The UI kit's game atlas: the game's own font glyphs and button icons drawn
// into one RGBA picture, packed as scripts/make-ui-kit-atlas.py packs it.
//
// Inputs are the bytes of the game's gfxfontlib_efigs.gfx and
// input_icons.gfx, read at run time; nothing is stored on disk.

#ifndef VISE_KIT_ATLAS_HPP
#define VISE_KIT_ATLAS_HPP

#include <algorithm>
#include <cstddef>
#include <cstdint>
#include <span>
#include <string>
#include <string_view>
#include <vector>

namespace vise::core {

struct KitGlyph {
    uint32_t code = 0u;
    uint16_t x = 0u;
    uint16_t y = 0u;
    uint16_t w = 0u;
    uint16_t h = 0u;
    int16_t xoff = 0;
    int16_t advance = 0;
};

struct KitFont {
    std::string face; // plain, bold, condensed, heavy
    uint32_t size = 0u;
    int32_t line = 0;
    int32_t ascent = 0;
    int32_t descent = 0;
    int32_t pad = 0;
    int32_t cap_top = 0; // first row of 'H' with alpha >= 128
    int32_t cap = 0;     // rows of 'H' with alpha >= 128
    std::vector<KitGlyph> glyphs;
};

struct KitIcon {
    std::string name; // btn_a, btn_dpad_up, ...
    uint16_t x = 0u;
    uint16_t y = 0u;
    uint16_t w = 0u;
    uint16_t h = 0u;
};

struct KitAtlas {
    uint32_t width = 0u;
    uint32_t height = 0u;
    std::vector<uint8_t> rgba; // width * height * 4, straight alpha
    std::vector<KitIcon> shapes; // the kit's own: white, circle, ring, ... backdrop
    std::vector<KitFont> fonts;
    std::vector<KitIcon> icons; // lock, arrow_right, arrow_left, tick (shapes), then buttons
};

inline constexpr uint32_t kit_atlas_width = 2048u;
inline constexpr uint32_t kit_atlas_max_height = 4096u;

// Which scalars make-ui-kit-atlas.py --charset packs. Latin is the shipped
// set (U+0020..U+007E plus the kit extras). Cyrillic is U+0400..U+04FF.
// Cjk is punctuation, kana and ideographs U+3000..U+9FFF plus hangul
// U+AC00..U+D7AF. All is those three, in that order, with no repeats.
enum class KitCharset : uint8_t { Latin, Cyrillic, Cjk, All };

// no-break space, then "£©°·éèàçöüäñ–—‘’“”•…€×←↑→↓" (make-ui-kit-atlas.py EXTRA).
inline constexpr uint32_t kit_extra_codes[] = {
    0xA0u,   0xA3u,   0xA9u,   0xB0u,   0xB7u,   0xE9u,   0xE8u,   0xE0u,   0xE7u,
    0xF6u,   0xFCu,   0xE4u,   0xF1u,   0x2013u, 0x2014u, 0x2018u, 0x2019u, 0x201Cu,
    0x201Du, 0x2022u, 0x2026u, 0x20ACu, 0xD7u,   0x2190u, 0x2191u, 0x2192u, 0x2193u,
};

struct KitCodeRange {
    uint32_t first;
    uint32_t last; // inclusive
};

inline constexpr KitCodeRange kit_cyrillic_ranges[] = {{0x0400u, 0x04FFu}};
inline constexpr KitCodeRange kit_cjk_ranges[] = {{0x3000u, 0x9FFFu}, {0xAC00u, 0xD7AFu}};

inline void append_kit_range(uint32_t first, uint32_t last, std::vector<uint32_t>& codes)
{
    codes.reserve(codes.size() + static_cast<std::size_t>(last - first) + 1u);
    for (uint32_t c = first; c <= last; ++c)
        codes.push_back(c);
}

inline void append_kit_charset(KitCharset charset, std::vector<uint32_t>& codes)
{
    const auto latin = [&codes]() {
        append_kit_range(32u, 126u, codes);
        codes.insert(codes.end(), std::begin(kit_extra_codes), std::end(kit_extra_codes));
    };
    const auto ranges = [&codes](std::span<const KitCodeRange> table) {
        for (const KitCodeRange& range : table)
            append_kit_range(range.first, range.last, codes);
    };
    if (charset == KitCharset::Latin || charset == KitCharset::All)
        latin();
    if (charset == KitCharset::Cyrillic || charset == KitCharset::All)
        ranges(kit_cyrillic_ranges);
    if (charset == KitCharset::Cjk || charset == KitCharset::All)
        ranges(kit_cjk_ranges);
}

// One scalar from UTF-8. A short or illegal sequence yields the lead byte
// (so a Latin-1 byte still round-trips) and moves one byte. False at the end.
inline bool kit_utf8_next(std::string_view text, std::size_t& index, uint32_t& code)
{
    if (index >= text.size())
        return false;
    const auto lead = static_cast<unsigned>(static_cast<uint8_t>(text[index]));
    const auto as_byte = [&]() {
        code = lead;
        ++index;
        return true;
    };
    if (lead < 0x80u)
        return as_byte();
    unsigned need = 0u;
    uint32_t cp = lead;
    uint32_t min_cp = 0u;
    if (lead < 0xC0u || lead >= 0xF8u)
        return as_byte();
    if (lead < 0xE0u) {
        need = 1u;
        cp = lead - 0xC0u;
        min_cp = 0x80u;
    } else if (lead < 0xF0u) {
        need = 2u;
        cp = lead - 0xE0u;
        min_cp = 0x800u;
    } else {
        need = 3u;
        cp = lead - 0xF0u;
        min_cp = 0x10000u;
    }
    if (index + need >= text.size())
        return as_byte();
    for (unsigned k = 1u; k <= need; ++k) {
        const auto cont = static_cast<unsigned>(static_cast<uint8_t>(text[index + k]));
        if (cont < 0x80u || cont >= 0xC0u)
            return as_byte();
        cp = (cp << 6) + (cont - 0x80u);
    }
    if (cp < min_cp || cp > 0x10FFFFu || (cp >= 0xD800u && cp <= 0xDFFFu))
        return as_byte();
    code = cp;
    index += static_cast<std::size_t>(need) + 1u;
    return true;
}

inline void kit_utf8_decode(std::string_view text, std::vector<uint32_t>& codes)
{
    std::size_t index = 0u;
    uint32_t code = 0u;
    while (kit_utf8_next(text, index, code))
        codes.push_back(code);
}

// glyphs must be ordered by KitGlyph::code. Missing scalars return null.
// This is a codepoint search, not a 256-slot table.
inline const KitGlyph* find_kit_glyph(std::span<const KitGlyph> glyphs, uint32_t code)
{
    const auto it = std::lower_bound(glyphs.begin(), glyphs.end(), code,
                                      [](const KitGlyph& glyph, uint32_t want) { return glyph.code < want; });
    if (it == glyphs.end() || it->code != code)
        return nullptr;
    return &*it;
}

// In make-ui-kit-atlas.py's order: the kit's own shapes, the button icons,
// then the four faces at 30 and 60 px (characters 32-126 and the kit's
// extras), placed size by size so the game's own fonts fit 2048x1024.
// Every face must be there; a missing button is left out (the kit
// keeps its stand-in for it).
bool build_kit_atlas(std::span<const uint8_t> fontlib,
                     std::span<const uint8_t> icons,
                     KitAtlas& out,
                     std::string& reason);

} // namespace vise::core

#endif // VISE_KIT_ATLAS_HPP
