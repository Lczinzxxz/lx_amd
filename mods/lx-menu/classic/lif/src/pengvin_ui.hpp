// Windows port of the PengVIn Cheat Menu card and controls (GPL-3.0-or-later).
// The palette and control proportions follow mods/lx-menu/src/{theme,render}.rs.
#pragma once

#include "gfx.hpp"

namespace pengvinUi {

constexpr uint32_t page = 0x0D0C0EF0;
constexpr uint32_t raised = 0x19171AFF;
constexpr uint32_t well = 0x080709FF;
constexpr uint32_t text = 0xF5F2F2FF;
constexpr uint32_t muted = 0xB4ABAEFF;
constexpr uint32_t caption = 0x9B9295FF;
constexpr uint32_t line = 0x322B2EFF;
constexpr uint32_t accent = 0xDC1A43FF;
constexpr uint32_t accentSoft = 0xFF6F8AFF;
constexpr uint32_t control = 0x221F23FF;
constexpr uint32_t hover = 0x2B272CFF;
constexpr uint32_t selected = 0x2A1D22FF;
constexpr uint32_t selectedLine = 0x68263AFF;
constexpr uint32_t rowText = 0xDCD5D7FF;

inline void outlined(float x, float y, float w, float h, float radius, float s, uint32_t fill, uint32_t border) {
    const float edge = std::max(1.f, gfx::snap(s));
    gfx::round(x, y, w, h, radius, border);
    gfx::round(x + edge, y + edge, w - 2 * edge, h - 2 * edge, radius - edge, fill);
}

inline void frame(float x, float y, float w, float h, float s) {
    const float r = 12 * s;
    gfx::round(x - 3 * s, y + 4 * s, w + 6 * s, h + 3 * s, r + 3 * s, 0x00000064);
    gfx::round(x - s, y + 2 * s, w + 2 * s, h + 2 * s, r + s, 0x00000064);
    gfx::round(x, y, w, h, r, page);
    gfx::round(x + 2 * s, y + 2 * s, w - 4 * s, 4 * s, 2 * s, accent);
}

inline void emblem(float x, float y, float s) {
    outlined(x, y, 32 * s, 32 * s, 7 * s, s, well, line);
    gfx::rect(x + 9 * s, y + 7 * s, 5 * s, 18 * s, accent);
    gfx::rect(x + 13 * s, y + 20 * s, 10 * s, 5 * s, accent);
}

inline void row(float x, float y, float w, float h, float s, bool focused, bool hovered) {
    if (focused) {
        outlined(x, y, w, h, 6 * s, s, selected, selectedLine);
        gfx::round(x + 3 * s, y + 5 * s, 3 * s, h - 10 * s, 1.5f * s, accent);
    } else if (hovered) {
        gfx::round(x, y, w, h, 6 * s, hover);
    }
}

inline void badge(const std::string& label, float x, float y, float w, float h, float s, bool primary = false,
                  bool hot = false) {
    outlined(x, y, w, h, 5 * s, s, primary ? (hot ? accentSoft : accent) : (hot ? hover : raised),
             primary ? (hot ? accentSoft : accent) : line);
    gfx::textMid(label, x + w / 2, y, h, 11.5f * s, primary ? 0xFFFFFFFF : muted, 1, 1);
}

inline void toggle(float right, float y, float h, float s, bool on, bool focused) {
    const float w = 32 * s, th = 16 * s;
    const float x = right - w, cy = y + h / 2;
    outlined(x, cy - th / 2, w, th, th / 2, s, on ? accent : (focused ? hover : control), on ? accent : line);
    gfx::disc(on ? right - 8 * s : x + 8 * s, cy, 5 * s, on ? 0xFFFFFFFF : muted);
}

}  // namespace pengvinUi
