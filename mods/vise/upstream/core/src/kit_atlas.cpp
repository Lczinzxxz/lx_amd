#include <vise/kit_atlas.hpp>

#include <vise/swf_raster.hpp>

#include <algorithm>
#include <cmath>
#include <iterator>
#include <limits>
#include <utility>

namespace vise::core {

namespace {

struct Face {
    const char* key;
    const char* font;
};

// Measured against the game's own screens: rows and body text, bold words,
// titles / tabs / headings, button hints (make-ui-kit-atlas.py).
constexpr Face faces[] = {
    {"plain", "gta_art_deco_regular"},
    {"bold", "gta_art_deco_bold"},
    {"condensed", "gta_art_deco_condensed_bold"},
    {"heavy", "gta_art_deco_condensed_heavy"},
};
constexpr int32_t sizes[] = {30, 60};

struct Button {
    const char* name;
    int number;
};

constexpr Button buttons[] = {
    {"btn_dpad_up", 4},   {"btn_dpad_down", 5},  {"btn_dpad_left", 6},  {"btn_dpad_right", 7},
    {"btn_dpad", 9},      {"btn_dpad_ud", 10},   {"btn_dpad_lr", 11},   {"btn_ls_up", 12},
    {"btn_ls_down", 13},  {"btn_ls_left", 14},   {"btn_ls_right", 15},  {"btn_l3", 16},
    {"btn_ls", 17},       {"btn_ls_ud", 18},     {"btn_ls_lr", 19},     {"btn_ls_turn", 20},
    {"btn_rs_up", 21},    {"btn_rs_down", 22},   {"btn_rs_left", 23},   {"btn_rs_right", 24},
    {"btn_r3", 25},       {"btn_rs", 26},        {"btn_rs_ud", 27},     {"btn_rs_lr", 28},
    {"btn_rs_turn", 29},  {"btn_a", 30},         {"btn_b", 31},         {"btn_x", 32},
    {"btn_y", 33},        {"btn_lb", 34},        {"btn_lt", 35},        {"btn_rb", 36},
    {"btn_rt", 37},       {"btn_menu", 38},      {"btn_view", 39},
};
constexpr double button_scale = 40 / 1280.0; // a round button 40 px high
constexpr int32_t button_pad = 1;

// Atlas.place: shelves left to right, a 1 px gap, a new shelf when full.
struct Packer {
    uint32_t x = 0u;
    uint32_t y = 0u;
    uint32_t row = 0u;

    bool place(uint32_t w, uint32_t h, uint32_t& at_x, uint32_t& at_y)
    {
        if (w > kit_atlas_width)
            return false;
        if (x + w > kit_atlas_width) {
            x = 0u;
            y = y + row + 1u;
            row = 0u;
        }
        if (y + h > kit_atlas_max_height)
            return false;
        at_x = x;
        at_y = y;
        x += w + 1u;
        row = std::max(row, h);
        return true;
    }
};

// One pixel of a shape: white with the coverage as alpha (Atlas.put).
void put_alpha(std::vector<uint8_t>& px, uint32_t x, uint32_t y, double a)
{
    const auto v = static_cast<uint8_t>(
        std::clamp<int64_t>(static_cast<int64_t>(std::nearbyint(a * 255)), 0, 255));
    const std::size_t i = (static_cast<std::size_t>(y) * kit_atlas_width + x) * 4u;
    px[i] = 255u;
    px[i + 1u] = 255u;
    px[i + 2u] = 255u;
    px[i + 3u] = v;
}

// Antialiased coverage of pixel (x, y): 4 x 4 samples, as the Python tool's coverage().
template <typename Inside>
double coverage(Inside inside, int x, int y)
{
    int hit = 0;
    for (int j = 0; j < 4; ++j) {
        for (int i = 0; i < 4; ++i) {
            if (inside(x + (i + 0.5) / 4, y + (j + 0.5) / 4))
                ++hit;
        }
    }
    return hit / 16.0;
}

// The backdrop gradients: colours measured on the game's screens at 5 x 4 points.
constexpr uint8_t backdrop[4][5][3] = {
    {{97, 61, 104}, {115, 68, 115}, {133, 76, 127}, {144, 80, 134}, {144, 80, 134}},
    {{82, 52, 91}, {93, 58, 101}, {109, 66, 112}, {127, 73, 123}, {144, 80, 134}},
    {{69, 44, 81}, {79, 50, 88}, {89, 56, 98}, {104, 63, 108}, {121, 71, 119}},
    {{66, 42, 78}, {66, 42, 78}, {76, 48, 86}, {86, 54, 94}, {95, 60, 102}},
};
constexpr uint8_t alert_backdrop[4][5][3] = {
    {{40, 59, 96}, {40, 68, 104}, {39, 86, 120}, {37, 105, 130}, {35, 113, 134}},
    {{40, 54, 91}, {40, 58, 95}, {40, 66, 103}, {38, 85, 118}, {37, 103, 129}},
    {{40, 55, 92}, {40, 54, 91}, {40, 57, 94}, {40, 65, 101}, {39, 80, 115}},
    {{40, 55, 92}, {40, 55, 92}, {40, 54, 91}, {40, 57, 94}, {40, 65, 100}},
};

// make-ui-kit-atlas.py add_shapes, value for value.
bool add_shapes(Packer& packer, std::vector<uint8_t>& px, std::vector<KitIcon>& out)
{
    bool ok = true;
    const auto shape = [&](const char* name, uint32_t w, uint32_t h, auto fn) {
        uint32_t x0 = 0u;
        uint32_t y0 = 0u;
        if (!ok || !packer.place(w, h, x0, y0)) {
            ok = false;
            return;
        }
        for (uint32_t y = 0; y < h; ++y) {
            for (uint32_t x = 0; x < w; ++x)
                put_alpha(px, x0 + x, y0 + y, fn(static_cast<int>(x), static_cast<int>(y)));
        }
        out.push_back(KitIcon{name, static_cast<uint16_t>(x0), static_cast<uint16_t>(y0),
                              static_cast<uint16_t>(w), static_cast<uint16_t>(h)});
    };
    constexpr double r = 32.0;
    shape("white", 8u, 8u, [](int, int) { return 1.0; });
    shape("circle", 64u, 64u, [](int x, int y) {
        return coverage([](double u, double v) { return (u - r) * (u - r) + (v - r) * (v - r) <= r * r; }, x, y);
    });
    shape("ring", 64u, 64u, [](int x, int y) {
        return coverage([](double u, double v) {
            const double d2 = (u - r) * (u - r) + (v - r) * (v - r);
            return (r - 5) * (r - 5) <= d2 && d2 <= r * r;
        }, x, y);
    });
    shape("soft", 64u, 64u, [](int x, int y) {
        const double f = std::max(0.0, 1.0 - std::hypot(x + 0.5 - r, y + 0.5 - r) / r);
        return f * f;
    });
    shape("fade_down", 4u, 64u, [](int, int y) { return 1.0 - (y + 0.5) / 64; });
    shape("fade_right", 64u, 4u, [](int x, int) { return 1.0 - (x + 0.5) / 64; });
    shape("fade_mid", 64u, 4u, [](int x, int) { return 1.0 - std::abs((x + 0.5) / 32 - 1.0); });
    const auto tri = [](double u, double v) { // pointing right, inside a 32x32 box
        return u >= 8 && std::abs(v - 16) <= (u - 8) * 0.75 && u <= 26;
    };
    shape("arrow", 32u, 32u, [&](int x, int y) {
        return coverage([&](double u, double v) { return tri(34 - u, v); }, x, y);
    });
    const auto check = [](double u, double v) {
        const auto seg = [u, v](double ax, double ay, double bx, double by, double wdt) {
            const double dx = bx - ax;
            const double dy = by - ay;
            const double t = std::max(0.0, std::min(1.0, ((u - ax) * dx + (v - ay) * dy) / (dx * dx + dy * dy)));
            return std::hypot(u - (ax + t * dx), v - (ay + t * dy)) <= wdt;
        };
        return seg(6, 17, 13, 24, 2.6) || seg(13, 24, 26, 8, 2.6);
    };
    shape("check", 32u, 32u, [&](int x, int y) { return coverage(check, x, y); });
    const auto chevron = [](double u, double v) { // a thin ">": two strokes meeting at (22, 16)
        const double d = std::abs(v - 16);
        if (d > 10)
            return false;
        const double xc = 22 - d * 0.75;
        return xc - 3.6 <= u && u <= xc;
    };
    shape("chevron_right", 32u, 32u, [&](int x, int y) { return coverage(chevron, x, y); });
    shape("chevron_left", 32u, 32u, [&](int x, int y) {
        return coverage([&](double u, double v) { return chevron(32 - u, v); }, x, y);
    });
    shape("tri_down", 32u, 32u, [](int x, int y) {
        return coverage([](double u, double v) { return v >= 6 && std::abs(u - 16) <= (26 - v) * 0.8; }, x, y);
    });
    shape("lock", 32u, 32u, [](int x, int y) {
        return coverage([](double u, double v) { // a padlock: shackle over a body
            const bool body = 7 <= u && u <= 25 && 14 <= v && v <= 27;
            const double d = std::hypot(u - 16, v - 13);
            const bool shackle = v <= 14 && 4.2 <= d && d <= 7.0;
            return body || shackle;
        }, x, y);
    });
    // Drawn stretched with the texel centres on the measured points; a copy of
    // each edge pixel round it keeps the neighbours out.
    const auto grid = [&](const char* name, const uint8_t (&colours)[4][5][3]) {
        uint32_t x0 = 0u;
        uint32_t y0 = 0u;
        if (!ok || !packer.place(5u + 2u, 4u + 2u, x0, y0)) {
            ok = false;
            return;
        }
        for (uint32_t y = 0; y < 6u; ++y) {
            for (uint32_t x = 0; x < 7u; ++x) {
                const auto& c = colours[std::min(3u, y == 0u ? 0u : y - 1u)][std::min(4u, x == 0u ? 0u : x - 1u)];
                const std::size_t i = (static_cast<std::size_t>(y0 + y) * kit_atlas_width + x0 + x) * 4u;
                px[i] = c[0];
                px[i + 1u] = c[1];
                px[i + 2u] = c[2];
                px[i + 3u] = 255u;
            }
        }
        out.push_back(KitIcon{name, static_cast<uint16_t>(x0 + 1u), static_cast<uint16_t>(y0 + 1u), 5u, 4u});
    };
    grid("backdrop", backdrop);
    grid("alert_backdrop", alert_backdrop);
    return ok;
}

const KitIcon* find_shape(const std::vector<KitIcon>& shapes, const char* name)
{
    for (const auto& s : shapes) {
        if (s.name == name)
            return &s;
    }
    return nullptr;
}

} // namespace

bool build_kit_atlas(std::span<const uint8_t> fontlib,
                     std::span<const uint8_t> icons,
                     KitAtlas& out,
                     std::string& reason)
{
    out = {};
    // Latin only. Cyrillic and CJK are append_kit_charset(); packing every
    // ideograph here would blow the 2048-wide picture. Glyphs stay in this
    // order (find_kit_glyph binary-searches a table sorted by code).
    std::vector<uint32_t> codes;
    append_kit_charset(KitCharset::Latin, codes);

    KitAtlas atlas;
    atlas.width = kit_atlas_width;
    std::vector<uint8_t> px(static_cast<std::size_t>(kit_atlas_width) * kit_atlas_max_height * 4u, 0u);
    Packer packer;
    const auto full = [&reason]() {
        reason = "the kit atlas is full";
        return false;
    };

    if (!add_shapes(packer, px, atlas.shapes))
        return full();
    // The kit's own images stand in for these game images (STAND_INS).
    const std::pair<const char*, const char*> stand_ins[] = {
        {"lock", "lock"}, {"arrow_right", "chevron_right"}, {"arrow_left", "chevron_left"}, {"tick", "check"}};
    for (const auto& [name, shape] : stand_ins) {
        const KitIcon* rect = find_shape(atlas.shapes, shape);
        atlas.icons.push_back(KitIcon{name, rect->x, rect->y, rect->w, rect->h});
    }

    for (const auto& button : buttons) {
        const std::string export_name =
            "platform_xbsx.input_icons.Main_Button_" + std::to_string(button.number);
        swf::IconBitmap icon;
        std::string why;
        if (!swf::render_icon(icons, export_name, button_scale, button_pad, icon, why))
            continue; // the kit keeps its stand-in for this button
        uint32_t ix = 0u;
        uint32_t iy = 0u;
        const auto iw = static_cast<uint32_t>(icon.w);
        const auto ih = static_cast<uint32_t>(icon.h);
        if (iw < 3u || ih < 3u)
            continue;
        if (!packer.place(iw, ih, ix, iy))
            return full();
        for (uint32_t y = 0; y < ih; ++y) {
            const std::size_t from = static_cast<std::size_t>(y) * iw * 4u;
            const std::size_t to = (static_cast<std::size_t>(iy + y) * kit_atlas_width + ix) * 4u;
            std::copy_n(icon.rgba.begin() + static_cast<std::ptrdiff_t>(from), iw * 4u,
                        px.begin() + static_cast<std::ptrdiff_t>(to));
        }
        atlas.icons.push_back(KitIcon{button.name, static_cast<uint16_t>(ix + 1u),
                                      static_cast<uint16_t>(iy + 1u), static_cast<uint16_t>(iw - 2u),
                                      static_cast<uint16_t>(ih - 2u)});
    }

    // Placed size by size (every face at 30 px, then every face at 60 px): a
    // row is as tall as its tallest glyph, so rows that mix the two sizes
    // waste space and the game's own fonts then need more than 1024 rows.
    // The game makes a 2048x1024 picture; it made none of 2048x2048.
    const std::size_t size_count = std::size(sizes);
    std::vector<KitFont> placed(std::size(faces) * size_count);
    for (std::size_t s = 0; s < size_count; ++s) {
        for (std::size_t f = 0; f < std::size(faces); ++f) {
            const Face& face = faces[f];
            const int32_t size = sizes[s];
            swf::FontRaster raster;
            if (!swf::rasterize_font(fontlib, face.font, size, codes, raster, reason))
                return false;
            KitFont font;
            font.face = face.key;
            font.size = static_cast<uint32_t>(size);
            font.line = raster.line;
            font.ascent = raster.ascent;
            font.descent = raster.descent;
            font.pad = swf::kPad;
            font.cap_top = 0;
            font.cap = size;
            for (const auto& glyph : raster.glyphs) {
                uint32_t gx = 0u;
                uint32_t gy = 0u;
                if (glyph.w < 1 || glyph.h < 1 ||
                    glyph.xoff < std::numeric_limits<int16_t>::min() ||
                    glyph.xoff > std::numeric_limits<int16_t>::max() ||
                    glyph.advance < std::numeric_limits<int16_t>::min() ||
                    glyph.advance > std::numeric_limits<int16_t>::max()) {
                    reason = "font " + std::string(face.font) + " has out-of-range glyph metrics";
                    return false;
                }
                const auto gw = static_cast<uint32_t>(glyph.w);
                const auto gh = static_cast<uint32_t>(glyph.h);
                if (!packer.place(gw, gh, gx, gy))
                    return full();
                for (uint32_t y = 0; y < gh; ++y) {
                    for (uint32_t x = 0; x < gw; ++x) {
                        const double a = glyph.code != 32u
                                             ? glyph.alpha[static_cast<std::size_t>(y) * gw + x] / 255.0
                                             : 0.0;
                        const auto v = static_cast<uint8_t>(
                            std::clamp<int64_t>(static_cast<int64_t>(std::nearbyint(a * 255)), 0, 255));
                        const std::size_t i =
                            (static_cast<std::size_t>(gy + y) * kit_atlas_width + gx + x) * 4u;
                        px[i] = 255u;
                        px[i + 1u] = 255u;
                        px[i + 2u] = 255u;
                        px[i + 3u] = v;
                    }
                }
                font.glyphs.push_back(KitGlyph{glyph.code, static_cast<uint16_t>(gx),
                                               static_cast<uint16_t>(gy), static_cast<uint16_t>(gw),
                                               static_cast<uint16_t>(gh),
                                               static_cast<int16_t>(glyph.xoff),
                                               static_cast<int16_t>(glyph.advance)});
                if (glyph.code == 72u) { // cap height: the rows of 'H' with ink
                    int32_t first = -1;
                    int32_t last = -1;
                    for (int32_t y = 0; y < glyph.h; ++y) {
                        uint8_t most = 0u;
                        for (int32_t x = 0; x < glyph.w; ++x)
                            most = std::max(most, glyph.alpha[static_cast<std::size_t>(y) * gw +
                                                              static_cast<std::size_t>(x)]);
                        if (most >= 128u) {
                            if (first < 0)
                                first = y;
                            last = y;
                        }
                    }
                    if (first >= 0) {
                        font.cap_top = first;
                        font.cap = last - first + 1;
                    }
                }
            }
            placed[f * size_count + s] = std::move(font);
        }
    }
    // The fonts keep their order: each face at 30, then at 60.
    for (auto& font : placed)
        atlas.fonts.push_back(std::move(font));

    const uint32_t used = packer.y + packer.row; // rows 0 .. used-1 hold pixels
    uint32_t height = 256u;
    while (height < used)
        height *= 2u;
    px.resize(static_cast<std::size_t>(kit_atlas_width) * height * 4u);
    px.shrink_to_fit();
    atlas.height = height;
    atlas.rgba = std::move(px);
    out = std::move(atlas);
    return true;
}

} // namespace vise::core
