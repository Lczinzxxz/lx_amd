#pragma once

// Procedural VISE Menu banner mesh. Fixed arrays only: the overlay walks this
// struct every frame and never allocates. Colors are derived from the active
// theme so Classic, Vice Dusk, Crimson, Emerald, and Midnight each keep their
// own accent instead of a shared purple gradient.

#include <cmath>
#include <cstddef>
#include <cstdint>
#include <type_traits>

namespace vise_menu {
namespace banner {

inline constexpr int kMenuThemeCount = 5;
inline constexpr int kBannerBeamCount = 4;
inline constexpr int kBannerGridFanCount = 7;
inline constexpr int kBannerGridHorizCount = 3;
inline constexpr int kPalmFrondCount = 5;
inline constexpr int kSkylineTowerCount = 6;
inline constexpr int kSkylineAntennaCount = 2;
inline constexpr int kCornerTickCount = 8;

inline constexpr int kPtBeam = 0;
inline constexpr int kPtGridFan = kPtBeam + kBannerBeamCount * 4;
inline constexpr int kPtGridHoriz = kPtGridFan + kBannerGridFanCount * 2;
inline constexpr int kPtTrunk = kPtGridHoriz + kBannerGridHorizCount * 2;
inline constexpr int kPtFrond = kPtTrunk + 4;
inline constexpr int kPtGem = kPtFrond + kPalmFrondCount * 4;
inline constexpr int kPtTower = kPtGem + 4;
inline constexpr int kPtAntenna = kPtTower + kSkylineTowerCount * 4;
inline constexpr int kPtTick = kPtAntenna + kSkylineAntennaCount * 2;
inline constexpr int kPtHairline = kPtTick + kCornerTickCount * 2;
inline constexpr int kPtSheen = kPtHairline + 4;
inline constexpr int kPtNeonGlow = kPtSheen + 4;
inline constexpr int kPtNeonCore = kPtNeonGlow + 4;
inline constexpr int kPtShimmer = kPtNeonCore + 4;
inline constexpr int kPtBadge = kPtShimmer + 2;
inline constexpr int kBannerMeshPoints = kPtBadge + 4;

struct Rgba {
    std::uint8_t r = 0;
    std::uint8_t g = 0;
    std::uint8_t b = 0;
    std::uint8_t a = 255;

    constexpr bool operator==(const Rgba&) const noexcept = default;
};

struct ThemeSource {
    Rgba header_tl;
    Rgba header_tr;
    Rgba header_bl;
    Rgba header_br;
    Rgba accent;
    Rgba accent_dim;
    Rgba footer_bg;
    Rgba toggle_on;
    Rgba toggle_on_sel;
};

struct BannerColors {
    Rgba sky_l;
    Rgba sky_r;
    Rgba mid_l;
    Rgba mid_r;
    Rgba low_l;
    Rgba low_r;
    Rgba horizon_l;
    Rgba horizon_r;
    Rgba beam;
    Rgba beam_soft;
    Rgba grid;
    Rgba shimmer;
    Rgba skyline;
    Rgba hairline;
    Rgba hairline_sheen;
    Rgba neon;
    Rgba neon_glow;
    Rgba tick;
    Rgba badge_fill;
    Rgba badge_line;
    Rgba badge_text;
    Rgba title;
    Rgba title_sub;
    Rgba title_shadow;
    Rgba crumb_top;
    Rgba crumb_bot;
    Rgba crumb_line;
    Rgba footer_top;
    Rgba footer_bot;
    Rgba footer_line;
};

struct Vec2 {
    float x = 0.0f;
    float y = 0.0f;
};

struct Quad {
    Vec2 p[4];
};

struct Seg {
    Vec2 a;
    Vec2 b;
};

struct Rect {
    float x0 = 0.0f;
    float y0 = 0.0f;
    float x1 = 0.0f;
    float y1 = 0.0f;
};

struct BannerGeometry {
    float x = 0.0f;
    float y = 0.0f;
    float w = 0.0f;
    float h = 0.0f;
    Quad beams[kBannerBeamCount];
    Seg grid_fan[kBannerGridFanCount];
    Seg grid_horiz[kBannerGridHorizCount];
    Quad palm_trunk;
    Quad palm_fronds[kPalmFrondCount];
    Quad crown_gem;
    Quad towers[kSkylineTowerCount];
    Seg antennas[kSkylineAntennaCount];
    Seg ticks[kCornerTickCount];
    Rect hairline;
    Rect sheen;
    Rect neon_glow;
    Rect neon_core;
    Seg shimmer;
    Rect badge;
};

constexpr std::uint8_t u8_channel(float v) noexcept {
    if (!(v > 0.0f)) {
        return 0;
    }
    if (v >= 255.0f) {
        return 255;
    }
    return static_cast<std::uint8_t>(v + 0.5f);
}

constexpr Rgba with_alpha(Rgba c, int alpha) noexcept {
    if (alpha < 0) {
        alpha = 0;
    }
    if (alpha > 255) {
        alpha = 255;
    }
    c.a = static_cast<std::uint8_t>(alpha);
    return c;
}

constexpr Rgba mul_rgb(Rgba c, float k) noexcept {
    return Rgba{
        u8_channel(static_cast<float>(c.r) * k),
        u8_channel(static_cast<float>(c.g) * k),
        u8_channel(static_cast<float>(c.b) * k),
        c.a,
    };
}

constexpr Rgba mix(Rgba a, Rgba b, float t) noexcept {
    if (!(t > 0.0f)) {
        return a;
    }
    if (t >= 1.0f) {
        return b;
    }
    const auto ch = [](std::uint8_t u, std::uint8_t v, float k) noexcept {
        return u8_channel(static_cast<float>(u) + (static_cast<float>(v) - static_cast<float>(u)) * k);
    };
    return Rgba{ch(a.r, b.r, t), ch(a.g, b.g, t), ch(a.b, b.b, t), ch(a.a, b.a, t)};
}

constexpr ThemeSource theme_classic() noexcept {
    return ThemeSource{
        {26, 84, 184, 250},
        {22, 72, 164, 250},
        {13, 53, 128, 250},
        {9, 38, 98, 250},
        {78, 158, 255, 255},
        {78, 158, 255, 115},
        {9, 20, 38, 242},
        {46, 230, 138, 255},
        {13, 138, 78, 255},
    };
}

constexpr ThemeSource theme_vice() noexcept {
    return ThemeSource{
        {27, 53, 136, 250},
        {68, 42, 140, 250},
        {114, 38, 126, 250},
        {140, 44, 126, 250},
        {46, 232, 255, 255},
        {46, 232, 255, 110},
        {22, 13, 36, 242},
        {46, 232, 255, 255},
        {0, 124, 148, 255},
    };
}

constexpr ThemeSource theme_crimson() noexcept {
    return ThemeSource{
        {186, 28, 42, 250},
        {148, 20, 32, 250},
        {102, 11, 20, 250},
        {72, 7, 13, 250},
        {255, 86, 102, 255},
        {255, 86, 102, 110},
        {34, 10, 14, 242},
        {52, 232, 142, 255},
        {13, 138, 78, 255},
    };
}

constexpr ThemeSource theme_emerald() noexcept {
    return ThemeSource{
        {26, 145, 88, 250},
        {20, 118, 70, 250},
        {11, 80, 47, 250},
        {7, 56, 32, 250},
        {60, 232, 146, 255},
        {60, 232, 146, 110},
        {9, 30, 20, 242},
        {68, 242, 155, 255},
        {12, 125, 68, 255},
    };
}

constexpr ThemeSource theme_midnight() noexcept {
    return ThemeSource{
        {36, 40, 50, 252},
        {26, 30, 38, 252},
        {16, 19, 25, 252},
        {10, 12, 16, 252},
        {240, 194, 84, 255},
        {240, 194, 84, 110},
        {13, 15, 20, 246},
        {240, 194, 84, 255},
        {158, 115, 18, 255},
    };
}

// theme_id matches ThemeId: 0 Classic, 1 Vice Dusk, 2 Crimson, 3 Emerald, 4 Midnight.
constexpr ThemeSource theme_palette(int theme_id) noexcept {
    switch (theme_id) {
        case 1:
            return theme_vice();
        case 2:
            return theme_crimson();
        case 3:
            return theme_emerald();
        case 4:
            return theme_midnight();
        case 0:
        default:
            return theme_classic();
    }
}

constexpr BannerColors derive_banner_colors(const ThemeSource& src) noexcept {
    const Rgba white{255, 255, 255, 255};
    const Rgba black{0, 0, 0, 255};
    BannerColors c{};
    c.sky_l = mul_rgb(src.header_tl, 0.40f);
    c.sky_r = mul_rgb(src.header_tr, 0.40f);
    c.mid_l = src.header_tl;
    c.mid_r = src.header_tr;
    c.low_l = src.header_bl;
    c.low_r = src.header_br;
    c.horizon_l = mul_rgb(mix(src.header_bl, src.accent, 0.50f), 0.78f);
    c.horizon_r = mul_rgb(mix(src.header_br, src.accent, 0.50f), 0.78f);
    c.beam = with_alpha(mix(white, src.accent, 0.72f), 24);
    c.beam_soft = with_alpha(mix(white, src.accent, 0.50f), 16);
    c.grid = with_alpha(mix(white, src.accent, 0.65f), 40);
    c.shimmer = with_alpha(src.accent, 150);
    c.skyline = with_alpha(mix(black, src.header_bl, 0.55f), 96);
    c.hairline = with_alpha(white, 220);
    c.hairline_sheen = with_alpha(white, 36);
    c.neon = with_alpha(src.accent, 255);
    c.neon_glow = with_alpha(src.accent, 88);
    c.tick = with_alpha(src.accent, 230);
    c.badge_fill = Rgba{5, 7, 11, 176};
    c.badge_line = with_alpha(src.accent, 255);
    c.badge_text = Rgba{246, 248, 252, 255};
    c.title = white;
    c.title_sub = with_alpha(mix(white, src.accent, 0.34f), 255);
    c.title_shadow = Rgba{0, 0, 0, 170};
    c.crumb_top = mix(Rgba{7, 9, 14, 248}, src.footer_bg, 0.20f);
    c.crumb_bot = mix(Rgba{2, 3, 6, 250}, src.footer_bg, 0.08f);
    c.crumb_line = with_alpha(src.accent, 90);
    c.footer_top = mix(src.footer_bg, src.accent, 0.14f);
    c.footer_bot = src.footer_bg;
    c.footer_line = with_alpha(src.accent, 255);
    return c;
}

inline float clampf(float v, float lo, float hi) noexcept {
    if (!(v > lo)) {
        return lo;
    }
    if (v > hi) {
        return hi;
    }
    return v;
}

inline float quad_area(const Quad& q) noexcept {
    float sum = 0.0f;
    for (int i = 0; i < 4; ++i) {
        const Vec2& a = q.p[i];
        const Vec2& b = q.p[(i + 1) & 3];
        sum += a.x * b.y - b.x * a.y;
    }
    return std::fabs(sum) * 0.5f;
}

inline Vec2 normalize_vec(Vec2 v) noexcept {
    const float m2 = v.x * v.x + v.y * v.y;
    if (!(m2 > 1.0e-8f)) {
        return Vec2{0.0f, -1.0f};
    }
    const float inv = 1.0f / std::sqrt(m2);
    return Vec2{v.x * inv, v.y * inv};
}

inline BannerGeometry build_banner_geometry(float x, float y, float w, float h) noexcept {
    if (!std::isfinite(x) || !std::isfinite(y)) {
        x = 0.0f;
        y = 0.0f;
    }
    if (!std::isfinite(w) || w < 8.0f) {
        w = 8.0f;
    }
    if (!std::isfinite(h) || h < 8.0f) {
        h = 8.0f;
    }

    BannerGeometry g{};
    g.x = x;
    g.y = y;
    g.w = w;
    g.h = h;

    const auto px = [x, y, w, h](float lx, float ly) noexcept {
        return Vec2{x + clampf(lx, 0.0f, w), y + clampf(ly, 0.0f, h)};
    };
    const auto rect_of = [&px](float x0, float y0, float x1, float y1) noexcept {
        const Vec2 a = px(x0, y0);
        const Vec2 b = px(x1, y1);
        Rect r{};
        r.x0 = a.x < b.x ? a.x : b.x;
        r.y0 = a.y < b.y ? a.y : b.y;
        r.x1 = a.x > b.x ? a.x : b.x;
        r.y1 = a.y > b.y ? a.y : b.y;
        return r;
    };

    const float neon_glow = clampf(h * 0.070f, 4.0f, 8.0f);
    const float neon_core = clampf(h * 0.028f, 2.0f, 3.0f);
    g.hairline = rect_of(0.0f, 0.0f, w, 1.0f);
    const float sheen_h = clampf(h * 0.075f, 3.0f, 8.0f);
    g.sheen = rect_of(0.0f, 1.0f, w, 1.0f + sheen_h);
    g.neon_core = rect_of(0.0f, h - neon_core, w, h);
    g.neon_glow = rect_of(0.0f, h - neon_core - neon_glow, w, h - neon_core);

    float bw = w * 0.16f;
    if (bw < 52.0f) {
        bw = 52.0f;
    }
    if (bw > 72.0f) {
        bw = 72.0f;
    }
    if (bw > w - 8.0f) {
        bw = w - 8.0f;
    }
    if (bw < 4.0f) {
        bw = 4.0f;
    }
    float bh = h * 0.20f;
    if (bh < 12.0f) {
        bh = 12.0f;
    }
    if (bh > 18.0f) {
        bh = 18.0f;
    }
    if (bh > h * 0.46f) {
        bh = h * 0.46f;
    }
    float bm = h * 0.07f;
    if (bm < 4.0f) {
        bm = 4.0f;
    }
    if (bm > 8.0f) {
        bm = 8.0f;
    }
    if (bm + bh > h - 2.0f) {
        bm = 2.0f;
    }
    float bx = w - bw - bm;
    if (bx < 2.0f) {
        bx = 2.0f;
    }
    g.badge = rect_of(bx, bm, bx + bw, bm + bh);

    // Architectural light beams. Horizontal caps, slanted sides, fully inside.
    struct BeamSpec {
        float u;
        float width;
        float slant;
    };
    constexpr BeamSpec kBeams[kBannerBeamCount] = {
        {0.07f, 0.050f, -0.09f},
        {0.28f, 0.100f, 0.12f},
        {0.56f, 0.070f, 0.09f},
        {0.76f, 0.046f, 0.06f},
    };
    for (int i = 0; i < kBannerBeamCount; ++i) {
        const float top0 = kBeams[i].u * w;
        const float top1 = top0 + kBeams[i].width * w;
        const float shift = kBeams[i].slant * w;
        Quad q{};
        q.p[0] = px(top0, 0.0f);
        q.p[1] = px(top1, 0.0f);
        q.p[2] = px(top1 - shift, h);
        q.p[3] = px(top0 - shift, h);
        g.beams[i] = q;
    }

    float band_bot = h - neon_glow - neon_core - 1.0f;
    float band_top = h * 0.70f;
    if (band_bot > h) {
        band_bot = h;
    }
    if (band_bot < 1.0f) {
        band_bot = 1.0f;
    }
    if (band_top > band_bot - 1.5f) {
        band_top = band_bot - 1.5f;
    }
    if (band_top < 0.0f) {
        band_top = 0.0f;
    }
    const float vp_x = w * 0.50f;
    const float vp_y = h * 0.50f;
    constexpr float kFanU[kBannerGridFanCount] = {0.08f, 0.20f, 0.34f, 0.50f, 0.66f, 0.80f, 0.92f};
    float fan_bot_x[kBannerGridFanCount] = {};
    const float span = band_bot - vp_y;
    for (int i = 0; i < kBannerGridFanCount; ++i) {
        const float x_bot = kFanU[i] * w;
        fan_bot_x[i] = x_bot;
        float x_top = x_bot;
        if (std::fabs(span) > 0.001f) {
            const float t = (band_top - vp_y) / span;
            x_top = vp_x + (x_bot - vp_x) * t;
        }
        g.grid_fan[i].a = px(x_top, band_top);
        g.grid_fan[i].b = px(x_bot, band_bot);
    }
    for (int i = 0; i < kBannerGridHorizCount; ++i) {
        const float t = (static_cast<float>(i) + 1.0f) / static_cast<float>(kBannerGridHorizCount + 1);
        const float ly = band_top + (band_bot - band_top) * t;
        float x_left = fan_bot_x[0];
        float x_right = fan_bot_x[kBannerGridFanCount - 1];
        if (std::fabs(span) > 0.001f) {
            const float u = (ly - vp_y) / span;
            x_left = vp_x + (fan_bot_x[0] - vp_x) * u;
            x_right = vp_x + (fan_bot_x[kBannerGridFanCount - 1] - vp_x) * u;
        }
        g.grid_horiz[i].a = px(x_left, ly);
        g.grid_horiz[i].b = px(x_right, ly);
    }

    const float trunk_bot = h - neon_glow - neon_core - 1.0f;
    const float trunk_top = h * 0.50f;
    const float trunk_x = w * 0.055f;
    const float trunk_w = clampf(w * 0.018f, 3.0f, 7.0f);
    g.palm_trunk.p[0] = px(trunk_x, trunk_bot);
    g.palm_trunk.p[1] = px(trunk_x + trunk_w, trunk_bot);
    g.palm_trunk.p[2] = px(trunk_x + trunk_w * 0.78f, trunk_top);
    g.palm_trunk.p[3] = px(trunk_x + trunk_w * 0.18f, trunk_top);

    const Vec2 crown{
        trunk_x + trunk_w * 0.48f,
        trunk_top,
    };
    const float frond_desired = (w * 0.115f < h * 0.42f) ? w * 0.115f : h * 0.42f;
    float frond_len = frond_desired;
    if (frond_len < 8.0f) {
        frond_len = 8.0f;
    }
    if (frond_len > w * 0.16f) {
        frond_len = w * 0.16f;
    }
    if (frond_len < 3.0f) {
        frond_len = 3.0f;
    }
    const float frond_hw = clampf(trunk_w * 0.55f, 1.6f, 3.2f);
    constexpr Vec2 kFrondDir[kPalmFrondCount] = {
        {-0.954f, -0.301f},
        {-0.548f, -0.837f},
        {0.020f, -1.000f},
        {0.582f, -0.813f},
        {0.924f, -0.382f},
    };
    const float palm_limit = w * 0.26f;
    for (int i = 0; i < kPalmFrondCount; ++i) {
        const Vec2 dir = normalize_vec(kFrondDir[i]);
        float len = frond_len;
        const auto room = [&](float dir_c, float pos, float limit, bool toward_limit) noexcept {
            if (toward_limit) {
                if (!(dir_c > 0.001f)) {
                    return len;
                }
                return (limit - pos) / dir_c;
            }
            if (!(dir_c < -0.001f)) {
                return len;
            }
            return (pos - limit) / -dir_c;
        };
        const float room_left = room(dir.x, crown.x, 1.5f, false);
        const float room_right = room(dir.x, crown.x, palm_limit, true);
        const float room_up = room(dir.y, crown.y, 1.5f, false);
        const float room_down = room(dir.y, crown.y, h - 1.5f, true);
        float scale = 1.0f;
        if (room_left < scale * len) {
            scale = room_left / len;
        }
        if (room_right < scale * len) {
            scale = room_right / len;
        }
        if (room_up < scale * len) {
            scale = room_up / len;
        }
        if (room_down < scale * len) {
            scale = room_down / len;
        }
        if (!(scale > 0.2f)) {
            scale = 0.2f;
        }
        if (scale < 1.0f) {
            len *= scale;
        }
        const Vec2 tip{crown.x + dir.x * len, crown.y + dir.y * len};
        const Vec2 n{-dir.y * frond_hw, dir.x * frond_hw};
        const auto palm_pt = [&px, palm_limit](float lx, float ly) noexcept {
            return px(clampf(lx, 0.0f, palm_limit), ly);
        };
        g.palm_fronds[i].p[0] = palm_pt(crown.x + n.x, crown.y + n.y);
        g.palm_fronds[i].p[1] = palm_pt(tip.x + n.x * 0.28f, tip.y + n.y * 0.28f);
        g.palm_fronds[i].p[2] = palm_pt(tip.x - n.x * 0.28f, tip.y - n.y * 0.28f);
        g.palm_fronds[i].p[3] = palm_pt(crown.x - n.x, crown.y - n.y);
    }

    const float gem = clampf(h * 0.045f, 3.2f, 6.0f);
    g.crown_gem.p[0] = px(clampf(crown.x, 0.0f, palm_limit), crown.y - gem);
    g.crown_gem.p[1] = px(clampf(crown.x + gem * 0.70f, 0.0f, palm_limit), crown.y);
    g.crown_gem.p[2] = px(clampf(crown.x, 0.0f, palm_limit), crown.y + gem * 0.80f);
    g.crown_gem.p[3] = px(clampf(crown.x - gem * 0.70f, 0.0f, palm_limit), crown.y);

    const float sky_left = w * 0.74f;
    const float sky_right = w - clampf(w * 0.012f, 3.0f, 7.0f);
    const float gap = clampf(w * 0.008f, 2.0f, 5.0f);
    float tower_w = (sky_right - sky_left - gap * static_cast<float>(kSkylineTowerCount - 1)) /
                    static_cast<float>(kSkylineTowerCount);
    if (!(tower_w > 2.0f)) {
        tower_w = 2.0f;
    }
    const float base_y = h - neon_glow - neon_core - 1.0f;
    const float badge_bottom = g.badge.y1 - y;
    float min_top = badge_bottom + 3.0f;
    if (min_top < 2.0f) {
        min_top = 2.0f;
    }
    float avail = base_y - min_top;
    if (avail < 4.0f) {
        avail = 4.0f;
        min_top = base_y - avail;
        if (min_top < 0.0f) {
            min_top = 0.0f;
        }
    }
    constexpr float kTowerFrac[kSkylineTowerCount] = {0.42f, 0.62f, 0.86f, 0.50f, 0.74f, 0.34f};
    constexpr int kAntennaTower[kSkylineAntennaCount] = {2, 4};
    for (int i = 0; i < kSkylineTowerCount; ++i) {
        const float x0 = sky_left + static_cast<float>(i) * (tower_w + gap);
        float th = avail * kTowerFrac[i];
        if (th < 3.0f) {
            th = 3.0f;
        }
        if (th > avail) {
            th = avail;
        }
        const float top = base_y - th;
        g.towers[i].p[0] = px(x0, base_y);
        g.towers[i].p[1] = px(x0 + tower_w, base_y);
        g.towers[i].p[2] = px(x0 + tower_w, top);
        g.towers[i].p[3] = px(x0, top);
    }
    for (int i = 0; i < kSkylineAntennaCount; ++i) {
        const Quad& tower = g.towers[kAntennaTower[i]];
        const float cx = (tower.p[2].x + tower.p[3].x) * 0.5f - x;
        const float top = tower.p[2].y - y;
        float reach = clampf(h * 0.055f, 3.0f, 8.0f);
        if (top - reach < min_top) {
            reach = top - min_top;
        }
        if (reach < 0.0f) {
            reach = 0.0f;
        }
        g.antennas[i].a = px(cx, top);
        g.antennas[i].b = px(cx, top - reach);
    }

    const float inset = clampf(h * 0.055f, 3.5f, 6.0f);
    const float tick = clampf(h * 0.11f, 6.0f, 12.0f);
    const float corners[4][2] = {
        {inset, inset},
        {w - inset, inset},
        {inset, h - inset},
        {w - inset, h - inset},
    };
    const float dirs[4][2] = {
        {1.0f, 1.0f},
        {-1.0f, 1.0f},
        {1.0f, -1.0f},
        {-1.0f, -1.0f},
    };
    for (int i = 0; i < 4; ++i) {
        const float cx = corners[i][0];
        const float cy = corners[i][1];
        g.ticks[i * 2].a = px(cx, cy);
        g.ticks[i * 2].b = px(cx + dirs[i][0] * tick, cy);
        g.ticks[i * 2 + 1].a = px(cx, cy);
        g.ticks[i * 2 + 1].b = px(cx, cy + dirs[i][1] * tick);
    }

    float shimmer_y = h - neon_core - neon_glow - 1.25f;
    if (shimmer_y < 1.0f) {
        shimmer_y = 1.0f;
    }
    if (shimmer_y > h - 1.0f) {
        shimmer_y = h - 1.0f;
    }
    g.shimmer.a = px(0.0f, shimmer_y);
    g.shimmer.b = px(w, shimmer_y);
    return g;
}

inline int collect_banner_points(const BannerGeometry& g, Vec2* out, int cap) noexcept {
    if (out == nullptr || cap < kBannerMeshPoints) {
        return -1;
    }
    int n = 0;
    const auto push = [&n, out](Vec2 v) noexcept {
        out[n] = v;
        ++n;
    };
    const auto push_quad = [&push](const Quad& q) noexcept {
        for (int i = 0; i < 4; ++i) {
            push(q.p[i]);
        }
    };
    const auto push_seg = [&push](const Seg& s) noexcept {
        push(s.a);
        push(s.b);
    };
    const auto push_rect = [&push](const Rect& r) noexcept {
        push(Vec2{r.x0, r.y0});
        push(Vec2{r.x1, r.y0});
        push(Vec2{r.x1, r.y1});
        push(Vec2{r.x0, r.y1});
    };
    for (int i = 0; i < kBannerBeamCount; ++i) {
        push_quad(g.beams[i]);
    }
    for (int i = 0; i < kBannerGridFanCount; ++i) {
        push_seg(g.grid_fan[i]);
    }
    for (int i = 0; i < kBannerGridHorizCount; ++i) {
        push_seg(g.grid_horiz[i]);
    }
    push_quad(g.palm_trunk);
    for (int i = 0; i < kPalmFrondCount; ++i) {
        push_quad(g.palm_fronds[i]);
    }
    push_quad(g.crown_gem);
    for (int i = 0; i < kSkylineTowerCount; ++i) {
        push_quad(g.towers[i]);
    }
    for (int i = 0; i < kSkylineAntennaCount; ++i) {
        push_seg(g.antennas[i]);
    }
    for (int i = 0; i < kCornerTickCount; ++i) {
        push_seg(g.ticks[i]);
    }
    push_rect(g.hairline);
    push_rect(g.sheen);
    push_rect(g.neon_glow);
    push_rect(g.neon_core);
    push_seg(g.shimmer);
    push_rect(g.badge);
    if (n != kBannerMeshPoints) {
        return -1;
    }
    return n;
}

static_assert(kMenuThemeCount == 5);
static_assert(kBannerMeshPoints > 64);
static_assert(kBannerMeshPoints < 256);
static_assert(theme_palette(0).accent.r == 78 && theme_palette(0).accent.b == 255);
static_assert(theme_palette(1).accent.g == 232);
static_assert(theme_palette(2).accent.r == 255 && theme_palette(2).accent.g == 86);
static_assert(theme_palette(3).accent.g == 232);
static_assert(theme_palette(4).accent.r == 240 && theme_palette(4).accent.g == 194);
static_assert(derive_banner_colors(theme_palette(0)).neon.b == 255);
static_assert(derive_banner_colors(theme_palette(2)).neon.r == 255);
static_assert(std::is_trivially_copyable_v<BannerGeometry>);
static_assert(std::is_trivially_copyable_v<BannerColors>);
static_assert(sizeof(BannerGeometry) < 8192);

} // namespace banner
} // namespace vise_menu
