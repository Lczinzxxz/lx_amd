// Drawing primitives for the VISE overlay, in pixels of the game window.
#pragma once
#include <windows.h>

#include <algorithm>
#include <cmath>
#include <cstdint>
#include <string>
#include <utility>

#include "../sdk/vicehook/main.h"

// The shim's own export: drawText with the overlay's face (0 Segoe UI, 1 Segoe UI Bold, 2 Bahnschrift).
VH_API void drawTextFont(const char* utf8, float x, float y, float size, uint32_t rgba, int align, int font);

namespace gfx {

// ---- palette (the launcher's) ----------------------------------------------------------------------
constexpr uint32_t BG = 0x0E0E11FF;
constexpr uint32_t SIDE = 0x121216FF;
constexpr uint32_t CARD = 0x18181DFF;
constexpr uint32_t CARD_HI = 0x202027FF;
constexpr uint32_t CTRL = 0x24242BFF;
constexpr uint32_t CTRL_HI = 0x2E2E37FF;
constexpr uint32_t LINE = 0x282830FF;
constexpr uint32_t TEXT = 0xECECF1FF;
constexpr uint32_t DIM = 0x9696A2FF;
constexpr uint32_t FAINT = 0x60606CFF;
constexpr uint32_t ACCENT = 0xC8202EFF;
constexpr uint32_t ACCENT_HI = 0xE2303FFF;
constexpr uint32_t WHITE = 0xFFFFFFFF;
constexpr uint32_t GREEN = 0x34D399FF;
constexpr uint32_t RED = 0xF87171FF;

inline std::string utf8(const std::wstring& w) {
    int n = WideCharToMultiByte(CP_UTF8, 0, w.c_str(), -1, nullptr, 0, nullptr, nullptr);
    std::string s(n > 0 ? n - 1 : 0, '\0');
    if (n > 1) WideCharToMultiByte(CP_UTF8, 0, w.c_str(), -1, s.data(), n, nullptr, nullptr);
    return s;
}

inline std::wstring g_dir;  // persistent menu data

// ---- the game window, in pixels ---------------------------------------------------------------------
inline float W = 1920, H = 1080;
inline HWND g_hwnd = nullptr;  // the game's window (the largest of this process)

inline BOOL CALLBACK findWindow(HWND hwnd, LPARAM lp) {
    DWORD pid = 0;
    GetWindowThreadProcessId(hwnd, &pid);
    if (pid != GetCurrentProcessId() || !IsWindowVisible(hwnd)) return TRUE;
    wchar_t cls[64];
    GetClassNameW(hwnd, cls, 64);
    if (wcscmp(cls, L"ViceHookOverlay") == 0) return TRUE;
    RECT rc;
    GetClientRect(hwnd, &rc);
    auto* best = reinterpret_cast<std::pair<HWND, long>*>(lp);
    long area = (rc.right - rc.left) * (rc.bottom - rc.top);
    if (area > best->second) *best = {hwnd, area};
    return TRUE;
}

inline void measureWindow() {
    static ULONGLONG next = 0;
    ULONGLONG now = GetTickCount64();
    if (now < next) return;
    next = now + 1000;
    std::pair<HWND, long> best{nullptr, 0};
    EnumWindows(findWindow, reinterpret_cast<LPARAM>(&best));
    if (!best.first) return;
    g_hwnd = best.first;
    RECT rc;
    GetClientRect(best.first, &rc);
    if (rc.right > 100 && rc.bottom > 100) {
        W = float(rc.right);
        H = float(rc.bottom);
    }
}

// ---- primitives, in pixels --------------------------------------------------------------------------
inline float snap(float v) { return std::round(v); }

inline void rect(float x, float y, float w, float h, uint32_t c) {
    x = snap(x); y = snap(y); w = snap(w); h = snap(h);
    if (w <= 0 || h <= 0) return;
    drawRect(x / W, y / H, w / W, h / H, c);
}

// Paint only disjoint strips, so the translucent backgrounds do not darken at the seams.
inline void round(float x, float y, float w, float h, float r, uint32_t c) {
    x = snap(x); y = snap(y); w = snap(w); h = snap(h);
    if (w <= 0 || h <= 0) return;
    const int radius = int(std::min(snap(r), std::floor(std::min(w, h) / 2.f)));
    if (radius <= 1) return rect(x, y, w, h, c);
    auto inset = [&](int row) {
        const float dy = radius - row - 0.5f;
        return int(std::floor(radius - std::sqrt(radius * radius - dy * dy) + 0.5f));
    };
    int top = 0, trim = inset(0);
    for (int row = 1; row <= radius; ++row) {
        const int next = row == radius ? -1 : inset(row);
        if (next == trim) continue;
        rect(x + trim, y + top, w - 2 * trim, float(row - top), c);
        rect(x + trim, y + h - row, w - 2 * trim, float(row - top), c);
        top = row;
        trim = next;
    }
    rect(x, y + radius, w, h - 2 * radius, c);
}

inline void disc(float cx, float cy, float r, uint32_t c) {
    const float d = snap(r * 2);
    round(cx - d / 2, cy - d / 2, d, d, d / 2, c);
}

// size: text height in pixels. align: 0 left, 1 centre, 2 right. y is the top of the line. font: 0 regular, 1 bold, 2 display.
inline void text(const std::string& s, float x, float y, float size, uint32_t c, int align = 0, int font = 0) {
    if (s.empty()) return;
    if (font) drawTextFont(s.c_str(), snap(x) / W, snap(y) / H, size / H, c, align, font);
    else drawText(s.c_str(), snap(x) / W, snap(y) / H, size / H, c, align);
}

// Text centred vertically in a box of height h starting at y (Segoe UI's line is ~1.33 x its size).
inline void textMid(const std::string& s, float x, float y, float h, float size, uint32_t c, int align = 0, int font = 0) {
    text(s, x, y + (h - size * 1.33f) / 2.f, size, c, align, font);
}

inline uint32_t mix(uint32_t a, uint32_t b, float t) {
    auto ch = [&](int sh) {
        float x = float((a >> sh) & 0xFF), y = float((b >> sh) & 0xFF);
        return uint32_t(x + (y - x) * t + 0.5f) << sh;
    };
    return ch(24) | ch(16) | ch(8) | ch(0);
}

}  // namespace gfx
