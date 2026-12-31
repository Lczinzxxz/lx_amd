#include <vise/offline_core.hpp>

#include "pause_button_icons.hpp"

#include <algorithm>
#include <array>
#include <cmath>
#include <cstdio>
#include <string_view>
#include <utility>

#ifndef VISE_RELEASE_VERSION_STR
#include <vise/update_reminder.hpp>
#define VISE_RELEASE_VERSION_STR VISE_RELEASE_VERSION
#endif

namespace vise::offline {
namespace {
using Input = Core::PauseInput;
using GamepadKind = Input::GamepadKind;
using SettingsValues = Core::ViseSettingsValues;
using pause_icons::IconId;
constexpr std::size_t visible_rows = 11;
constexpr std::size_t visible_rows_with_settings = 10;

struct Rect {
    float x, y, w, h;
    bool contains(const Input& in) const noexcept
    {
        return in.x >= x && in.x < x + w && in.y >= y && in.y < y + h;
    }
};

// Matches VI's native GAME left sidebar (Save Game / Load Game / New Game):
// left-anchored #20202C column (516 / 1024 * h wide), leaving the blurred live
// game visible across the entire right portion of the viewport.
struct Layout {
    float scale;
    float sidebar_w;
    float header_x, header_y;
    float top_div_y, footer_div_y, footer_y;
    float row_h, pill_h;
    Rect list;
    Rect settings_row;

    Layout(float w, float h) noexcept
    {
        scale = h / 1024.f;
        sidebar_w = std::min(w, 516.f * scale);
        const float margin_x = std::min(31.f * scale, sidebar_w * 0.1f);
        const float content_w = std::max(0.f, sidebar_w - 2.f * margin_x);
        header_x = margin_x + 2.f * scale;
        header_y = 41.f * scale;
        top_div_y = 205.f * scale;
        row_h = 60.5f * scale;
        pill_h = 59.f * scale;
        list = {margin_x, 206.f * scale, content_w, row_h * static_cast<float>(visible_rows)};
        footer_div_y = 941.f * scale;
        footer_y = 958.f * scale;
        settings_row = {margin_x, footer_div_y - pill_h - 12.f * scale, content_w, pill_h};
    }
};

struct PageView {
    struct Label {
        std::array<char, Core::max_pause_label> bytes;
        std::size_t size;
    };
    std::array<Label, visible_rows> labels{};
    std::size_t first = 0, selected = 0, count = 0;
    bool gamepad = false;
    bool settings_selected = false;
    bool has_settings = false;
};

void backdrop(const vise_draw_api_v1& d, const Layout& layout) noexcept
{
    // Opaque only across the left sidebar column so the underlying native main
    // pause sidebar cannot bleed through, while keeping the right blurred game
    // completely unobstructed (just like the native GAME sub-sidebar).
    d.draw_rect_gradient(d.ctx, 0.f, 0.f, layout.sidebar_w, d.viewport_height,
                         32.f / 255.f, 32.f / 255.f, 44.f / 255.f, 1.f,
                         32.f / 255.f, 32.f / 255.f, 44.f / 255.f, 1.f,
                         VISE_GRADIENT_VERTICAL);
}

void draw_divider(const vise_draw_api_v1& d, float x, float y, float w, float s,
                  float alpha) noexcept
{
    d.draw_rect_gradient(d.ctx, x, y, w, std::max(1.f, 1.5f * s),
                         1.f, 1.f, 1.f, 0.28f * alpha,
                         1.f, 1.f, 1.f, 0.08f * alpha,
                         VISE_GRADIENT_HORIZONTAL);
}

void draw_highlight_pill(const vise_draw_api_v1& d, float x, float y, float w, float h, float s,
                         float alpha) noexcept
{
    const float split = w * 0.45f;
    const float hi = 249.f / 255.f;
    d.draw_rect(d.ctx, x, y, split, h, hi, hi, hi, alpha, 0.f);
    d.draw_rect_gradient(d.ctx, x + split, y, w - split, h,
                         hi, hi, hi, alpha,
                         99.f / 255.f, 99.f / 255.f, 107.f / 255.f, alpha,
                         VISE_GRADIENT_HORIZONTAL);
    const float border = std::max(1.f, 1.f * s);
    d.draw_rect(d.ctx, x + w - border, y, border, h, 1.f, 1.f, 1.f, 0.28f * alpha, 0.f);
    d.draw_rect_gradient(d.ctx, x + split, y, w - split, border,
                         1.f, 1.f, 1.f, 0.f, 1.f, 1.f, 1.f, 0.22f * alpha,
                         VISE_GRADIENT_HORIZONTAL);
    d.draw_rect_gradient(d.ctx, x + split, y + h - border, w - split, border,
                         1.f, 1.f, 1.f, 0.f, 1.f, 1.f, 1.f, 0.22f * alpha,
                         VISE_GRADIENT_HORIZONTAL);
}

// Draws a crisp 3-bar native Settings sliders glyph.
void draw_sliders_icon(const vise_draw_api_v1& d, float x, float y, float size,
                       float r, float g, float b, float a) noexcept
{
    const float line_w = std::max(1.5f, std::round(size * 0.095f));
    const float knob_w = std::max(3.f, std::round(size * 0.22f));
    const float knob_h = std::max(2.f, std::round(size * 0.14f));
    const float xs[3] = {
        std::round(x + size * 0.20f),
        std::round(x + size * 0.50f),
        std::round(x + size * 0.80f),
    };
    const float knobs[3] = {0.32f, 0.68f, 0.42f};
    for (int i = 0; i < 3; ++i) {
        d.draw_rect(d.ctx, xs[i] - line_w * 0.5f, y + size * 0.10f, line_w, size * 0.80f,
                    r, g, b, a, 0.f);
        d.draw_rect(d.ctx, xs[i] - knob_w * 0.5f, y + size * knobs[i] - knob_h * 0.5f,
                    knob_w, knob_h, r, g, b, a, 1.f);
    }
}

void paint(const vise_draw_api_v1& d, const Layout& layout, const PageView& page,
           float alpha) noexcept
{
    backdrop(d, layout);
    const float s = layout.scale;
    const auto& list = layout.list;
    const auto text = [&](float x, float y, std::string_view str, float size_px, int weight,
                          float r, float g, float b, float a, int align = VISE_TEXT_ALIGN_LEFT) {
        const vise_str_view_t label{str.data(), str.size()};
        d.draw_text_px(d.ctx, x, y, label, std::max(1.f, std::round(size_px)), weight,
                       r, g, b, a, align);
    };

    // Bold uppercase condensed header matching "GAME".
    text(layout.header_x, layout.header_y, "VISE PLUGINS", 42.f * s, VISE_TEXT_WEIGHT_BOLD,
         0.95f, 0.95f, 0.97f, alpha);
    draw_divider(d, list.x, layout.top_div_y, list.w, s, alpha);

    const float font_px = std::max(1.f, std::round(24.f * s));
    const float text_offset_y = (layout.pill_h - font_px) * 0.44f;
    const float text_offset_x = 17.f * s;
    const std::size_t max_rows = page.has_settings ? visible_rows_with_settings : visible_rows;
    const auto shown = page.count > page.first ? std::min(max_rows, page.count - page.first) : 0u;
    for (std::size_t i = 0; i < shown; ++i) {
        const bool selected = !page.settings_selected && (page.first + i == page.selected);
        const float y = list.y + static_cast<float>(i) * layout.row_h;
        if (selected)
            draw_highlight_pill(d, list.x, y, list.w, layout.pill_h, s, alpha);

        const auto& label = page.labels[i];
        if (d.push_clip_rect && d.pop_clip_rect)
            d.push_clip_rect(d.ctx, list.x, y, std::max(0.f, list.w - 20.f * s), layout.pill_h);
        if (selected) {
            text(list.x + text_offset_x, y + text_offset_y, {label.bytes.data(), label.size},
                 font_px, VISE_TEXT_WEIGHT_SEMIBOLD,
                 20.f / 255.f, 20.f / 255.f, 24.f / 255.f, alpha);
        } else {
            text(list.x + text_offset_x, y + text_offset_y, {label.bytes.data(), label.size},
                 font_px, VISE_TEXT_WEIGHT_REGULAR,
                 236.f / 255.f, 236.f / 255.f, 242.f / 255.f, alpha);
        }
        if (d.push_clip_rect && d.pop_clip_rect)
            d.pop_clip_rect(d.ctx);
    }

    draw_divider(d, list.x, list.y + static_cast<float>(shown) * layout.row_h + 1.f * s,
                 list.w, s, alpha);

    if (page.count > max_rows) {
        const float list_h = layout.row_h * static_cast<float>(max_rows);
        const float step = list_h / static_cast<float>(page.count);
        const float bar_x = list.x + list.w + 8.f * s;
        const float bar_w = std::max(2.f, 3.f * s);
        d.draw_rect(d.ctx, bar_x, list.y, bar_w, list_h, 1.f, 1.f, 1.f, 0.14f * alpha, 0.f);
        d.draw_rect(d.ctx, bar_x, list.y + static_cast<float>(page.first) * step, bar_w,
                    static_cast<float>(max_rows) * step, 0.92f, 0.92f, 0.95f, 0.78f * alpha,
                    0.f);
    }

    // Bottom-anchored selectable VISE Settings row right above the version footer.
    if (page.has_settings) {
        const auto& sr = layout.settings_row;
        draw_divider(d, sr.x, sr.y - 10.f * s, sr.w, s, alpha * 0.75f);
        if (page.settings_selected)
            draw_highlight_pill(d, sr.x, sr.y, sr.w, sr.h, s, alpha);
        const float icon_sz = std::round(24.f * s);
        const float icon_x = sr.x + text_offset_x;
        const float icon_y = sr.y + (sr.h - icon_sz) * 0.5f;
        const float fg_r = page.settings_selected ? 20.f / 255.f : 236.f / 255.f;
        const float fg_g = page.settings_selected ? 20.f / 255.f : 236.f / 255.f;
        const float fg_b = page.settings_selected ? 24.f / 255.f : 242.f / 255.f;
        draw_sliders_icon(d, icon_x, icon_y, icon_sz, fg_r, fg_g, fg_b, alpha);
        text(icon_x + icon_sz + 14.f * s, sr.y + text_offset_y, "VISE Settings", font_px,
             page.settings_selected ? VISE_TEXT_WEIGHT_SEMIBOLD : VISE_TEXT_WEIGHT_REGULAR,
             fg_r, fg_g, fg_b, alpha);
    }

    // Bottom footer matching "Build 930.048.020" in the native GAME sidebar.
    draw_divider(d, list.x, layout.footer_div_y, list.w, s, alpha);
    const float footer_px = std::max(1.f, std::round(22.f * s));
    text(layout.header_x, layout.footer_y, "VISE " VISE_RELEASE_VERSION_STR, footer_px,
         VISE_TEXT_WEIGHT_REGULAR, 210.f / 255.f, 210.f / 255.f, 218.f / 255.f, alpha);

    if (page.settings_selected) {
        text(list.x + list.w, layout.footer_y, "SETTINGS", footer_px, VISE_TEXT_WEIGHT_REGULAR,
             170.f / 255.f, 170.f / 255.f, 182.f / 255.f, alpha, VISE_TEXT_ALIGN_RIGHT);
    } else {
        char count[32]{};
        std::snprintf(count, sizeof(count), "%zu / %zu", page.selected + 1, page.count);
        text(list.x + list.w, layout.footer_y, count, footer_px, VISE_TEXT_WEIGHT_REGULAR,
             170.f / 255.f, 170.f / 255.f, 182.f / 255.f, alpha, VISE_TEXT_ALIGN_RIGHT);
    }
}

// ---- Native-style two-column VISE SETTINGS page -----------------------------

enum class SettingKey : uint8_t {
    HideCursor = 0,
    AutoSkipIntro,
    SkipIntroVideos,
    UpdateReminder,
    FrameGenCompat,
    SaveBlob,
    LuauWatch,
    LogLevel,
    GameUiPhone,
    GameUiText,
};

struct SettingRowDef {
    SettingKey key;
    const char* section; // Non-null starts a new grouped section header.
    const char* label;
    const char* description;
    bool live;
    bool is_cycle; // false = bool pill toggle, true = < Value > selector
};

constexpr SettingRowDef kGeneralRows[] = {
    {SettingKey::HideCursor, "QUALITY OF LIFE", "Hide Cursor on Controller",
     "Automatically hides the Windows mouse cursor over the game window while using a controller and restores it as soon as you move the mouse or type.",
     true, false},
    {SettingKey::AutoSkipIntro, nullptr, "Auto-Skip Title Screen",
     "Automatically advances past the startup title screen into gameplay, even if the game window is in the background.",
     false, false},
    {SettingKey::SkipIntroVideos, nullptr, "Skip Intro Videos",
     "Skips startup logo and intro Bink videos before gameplay begins while leaving in-world TVs and menus untouched. Yields to recognized runner skip settings and common IAT/inline hooks.",
     false, false},
    {SettingKey::UpdateReminder, nullptr, "Update Reminder",
     "Checks GitHub once per session and displays a subtle bottom-right watermark when a newer VISE release is available.",
     true, false},
    {SettingKey::FrameGenCompat, "COMPATIBILITY", "Frame Gen Compatibility",
     "Controls how VISE coordinates its in-process DX12 overlay with DLSS/FSR Frame Generation. Auto keeps overlays active when plugins need them; Safe prioritizes Frame Generation.",
     false, true},
    {SettingKey::SaveBlob, nullptr, "Story Save Blobs",
     "Stores plugin and script state inside story save files. Turn off only if a runner's save subsystem conflicts with save hooks.",
     false, false},
};

constexpr SettingRowDef kAdvancedRows[] = {
    {SettingKey::LuauWatch, "RUNTIME & HOOKS", "Luau Script Hot-Reload",
     "Watches the scripts directory and automatically reloads edited Luau scripts without restarting the game.",
     false, false},
    {SettingKey::LogLevel, nullptr, "Log Level",
     "Minimum severity written to vise.log. Keep Info for normal play or switch to Debug when troubleshooting a plugin.",
     false, true},
    {SettingKey::GameUiPhone, nullptr, "Game UI Phone Hooks",
     "Enables VISE's native phone app, contacts, and messaging hooks. Disable only if another mod hooks the same phone functions.",
     false, false},
    {SettingKey::GameUiText, nullptr, "Game UI Text Hooks",
     "Enables VISE's custom text label and override hooks. Disable only if another mod hooks the same text lookup function.",
     false, false},
};

std::pair<const SettingRowDef*, std::size_t> tab_rows(uint8_t tab) noexcept
{
    if (tab == 0)
        return {kGeneralRows, std::size(kGeneralRows)};
    return {kAdvancedRows, std::size(kAdvancedRows)};
}

bool get_bool_setting(const SettingsValues& v, SettingKey k) noexcept
{
    switch (k) {
    case SettingKey::HideCursor: return v.hide_cursor;
    case SettingKey::AutoSkipIntro: return v.auto_skip_intro;
    case SettingKey::SkipIntroVideos: return v.skip_intro_videos;
    case SettingKey::UpdateReminder: return v.update_reminder;
    case SettingKey::SaveBlob: return v.enable_save_blob;
    case SettingKey::LuauWatch: return v.enable_luau_watch;
    case SettingKey::GameUiPhone: return v.game_ui_phone;
    case SettingKey::GameUiText: return v.game_ui_text;
    default: return false;
    }
}

const char* get_cycle_label(const SettingsValues& v, SettingKey k) noexcept
{
    if (k == SettingKey::FrameGenCompat) {
        switch (v.frame_gen_compat) {
        case 1: return "Safe";
        case 2: return "Off";
        default: return "Auto";
        }
    }
    if (k == SettingKey::LogLevel) {
        switch (v.log_level) {
        case 0: return "Error";
        case 1: return "Warn";
        case 3: return "Debug";
        default: return "Info";
        }
    }
    return "";
}

bool apply_setting_delta(SettingsValues& v, SettingKey k, int delta) noexcept
{
    switch (k) {
    case SettingKey::HideCursor: v.hide_cursor = !v.hide_cursor; return true;
    case SettingKey::AutoSkipIntro: v.auto_skip_intro = !v.auto_skip_intro; return true;
    case SettingKey::SkipIntroVideos: v.skip_intro_videos = !v.skip_intro_videos; return true;
    case SettingKey::UpdateReminder: v.update_reminder = !v.update_reminder; return true;
    case SettingKey::SaveBlob: v.enable_save_blob = !v.enable_save_blob; return true;
    case SettingKey::LuauWatch: v.enable_luau_watch = !v.enable_luau_watch; return true;
    case SettingKey::GameUiPhone: v.game_ui_phone = !v.game_ui_phone; return true;
    case SettingKey::GameUiText: v.game_ui_text = !v.game_ui_text; return true;
    case SettingKey::FrameGenCompat: {
        const int cur = static_cast<int>(v.frame_gen_compat) % 3;
        v.frame_gen_compat = static_cast<uint8_t>((cur + delta + 3) % 3);
        return true;
    }
    case SettingKey::LogLevel: {
        const int cur = static_cast<int>(v.log_level) % 4;
        v.log_level = static_cast<uint8_t>((cur + delta + 4) % 4);
        return true;
    }
    }
    return false;
}

void draw_wrapped_text(const vise_draw_api_v1& d, float x, float y, float max_w,
                       std::string_view text, float size_px, float line_h,
                       float r, float g, float b, float a) noexcept
{
    std::size_t pos = 0;
    float cur_y = y;
    const auto measure = [&](std::string_view sv) -> float {
        if (d.measure_text_px) {
            float mw = 0.f, mh = 0.f;
            const vise_str_view_t v{sv.data(), sv.size()};
            d.measure_text_px(d.ctx, v, size_px, VISE_TEXT_WEIGHT_REGULAR, &mw, &mh);
            if (mw > 0.f)
                return mw;
        }
        return static_cast<float>(sv.size()) * size_px * 0.52f;
    };
    while (pos < text.size()) {
        while (pos < text.size() && text[pos] == ' ')
            ++pos;
        if (pos >= text.size())
            break;
        std::size_t end = pos;
        std::size_t last_fit = pos;
        while (end < text.size()) {
            std::size_t next_space = text.find(' ', end);
            if (next_space == std::string_view::npos)
                next_space = text.size();
            const std::string_view candidate = text.substr(pos, next_space - pos);
            if (measure(candidate) <= max_w || last_fit == pos) {
                last_fit = next_space;
                end = next_space + 1;
            } else {
                break;
            }
        }
        const std::string_view line = text.substr(pos, last_fit - pos);
        const vise_str_view_t v{line.data(), line.size()};
        d.draw_text_px(d.ctx, x, cur_y, v, size_px, VISE_TEXT_WEIGHT_REGULAR,
                       r, g, b, a, VISE_TEXT_ALIGN_LEFT);
        cur_y += line_h;
        pos = last_fit;
    }
}

void draw_selected_row_bar(const vise_draw_api_v1& d, float x, float y, float w, float h,
                           float alpha) noexcept
{
    const float sx = std::round(x);
    const float sy = std::round(y);
    const float sh = std::round(h);
    const float solid_w = std::round(w * 0.32f);
    const float fade_x = sx + solid_w;
    const float fade_w = std::max(0.f, w - solid_w);
    d.draw_rect(d.ctx, sx, sy, solid_w, sh, 0.99f, 0.98f, 1.0f, 0.98f * alpha, 0.f);
    if (fade_w > 0.f) {
        d.draw_rect_gradient(d.ctx, fade_x, sy, fade_w, sh,
                             0.99f, 0.98f, 1.0f, 0.98f * alpha,
                             0.80f, 0.74f, 0.84f, 0.28f * alpha,
                             VISE_GRADIENT_HORIZONTAL);
    }
}

void draw_pill_toggle(const vise_draw_api_v1& d, float x, float y, float w, float h,
                      bool on, bool selected, float alpha) noexcept
{
    const float radius = h * 0.5f;
    if (on) {
        d.draw_rect(d.ctx, x, y, w, h, 0.937f, 0.459f, 0.663f, 0.96f * alpha, radius);
        if (d.draw_rect_outline) {
            const float or_ = selected ? 0.16f : 1.00f;
            const float og = selected ? 0.11f : 0.94f;
            const float ob = selected ? 0.22f : 0.98f;
            d.draw_rect_outline(d.ctx, x, y, w, h, or_, og, ob, 0.55f * alpha, radius, 1.2f);
        }
    } else {
        const float br = selected ? 0.48f : 0.31f;
        const float bg = selected ? 0.42f : 0.22f;
        const float bb = selected ? 0.52f : 0.36f;
        d.draw_rect(d.ctx, x, y, w, h, br, bg, bb, 0.65f * alpha, radius);
        if (d.draw_rect_outline) {
            const float or_ = selected ? 0.24f : 0.85f;
            const float og = selected ? 0.18f : 0.78f;
            const float ob = selected ? 0.30f : 0.90f;
            d.draw_rect_outline(d.ctx, x, y, w, h, or_, og, ob, 0.35f * alpha, radius, 1.0f);
        }
    }
    const float pad = h * 0.15f;
    const float knob = h - pad * 2.f;
    const float kx = on ? (x + w - knob - pad) : (x + pad);
    const float ky = y + pad;
    if (on)
        d.draw_rect(d.ctx, kx, ky, knob, knob, 0.99f, 0.98f, 1.0f, alpha, knob * 0.5f);
    else
        d.draw_rect(d.ctx, kx, ky, knob, knob, 0.92f, 0.88f, 0.95f, 0.90f * alpha, knob * 0.5f);
}

void draw_footer_prompt(const vise_draw_api_v1& d, float& right_x, float cy, float s,
                        std::string_view label, IconId icon, std::string_view fallback_key,
                        float alpha) noexcept
{
    const float icon_sz = std::round(30.f * s);
    const float ix = right_x - icon_sz;
    const float iy = cy - icon_sz * 0.5f;
    if (!pause_icons::draw_icon(d, icon, ix, iy, icon_sz, 0.97f, 0.97f, 0.99f, alpha)) {
        // Fallback pill if canvases are unavailable (e.g., offline test host).
        const float pw = std::max(icon_sz, static_cast<float>(fallback_key.size()) * 11.f * s + 14.f * s);
        const float px = right_x - pw;
        d.draw_rect(d.ctx, px, cy - 14.f * s, pw, 28.f * s, 0.95f, 0.95f, 0.98f, alpha, 5.f * s);
        const vise_str_view_t kv{fallback_key.data(), fallback_key.size()};
        d.draw_text_px(d.ctx, px + pw * 0.5f, cy - 9.f * s, kv, std::round(15.f * s),
                       VISE_TEXT_WEIGHT_BOLD, 0.08f, 0.08f, 0.11f, alpha, VISE_TEXT_ALIGN_CENTER);
        right_x = px - 10.f * s;
    } else {
        right_x = ix - 10.f * s;
    }
    const vise_str_view_t lv{label.data(), label.size()};
    const float text_sz = std::max(1.f, std::round(18.f * s));
    d.draw_text_px(d.ctx, right_x, cy - text_sz * 0.54f, lv, text_sz, VISE_TEXT_WEIGHT_SEMIBOLD,
                   0.95f, 0.95f, 0.98f, alpha, VISE_TEXT_ALIGN_RIGHT);
    float lw = static_cast<float>(label.size()) * text_sz * 0.56f;
    if (d.measure_text_px) {
        float mw = 0.f, mh = 0.f;
        d.measure_text_px(d.ctx, lv, text_sz, VISE_TEXT_WEIGHT_SEMIBOLD, &mw, &mh);
        if (mw > 0.f)
            lw = mw;
    }
    right_x -= lw + 28.f * s;
}

IconId icon_accept(bool gamepad, GamepadKind kind) noexcept
{
    if (!gamepad) return IconId::KeyEnter;
    switch (kind) {
    case GamepadKind::playstation: return IconId::PsCross;
    case GamepadKind::nintendo: return IconId::SwitchB;
    default: return IconId::XboxA;
    }
}

IconId icon_back(bool gamepad, GamepadKind kind) noexcept
{
    if (!gamepad) return IconId::KeyEsc;
    switch (kind) {
    case GamepadKind::playstation: return IconId::PsCircle;
    case GamepadKind::nintendo: return IconId::SwitchA;
    default: return IconId::XboxB;
    }
}

IconId icon_lr(bool gamepad, GamepadKind kind) noexcept
{
    if (!gamepad) return IconId::KeyArrowsLr;
    switch (kind) {
    case GamepadKind::playstation: return IconId::PsDpadLr;
    case GamepadKind::nintendo: return IconId::SwitchDpadLr;
    default: return IconId::XboxDpadLr;
    }
}

IconId icon_lb(bool gamepad, GamepadKind kind) noexcept
{
    if (!gamepad) return IconId::KeyQ;
    switch (kind) {
    case GamepadKind::playstation: return IconId::PsL1;
    case GamepadKind::nintendo: return IconId::SwitchL;
    default: return IconId::XboxLb;
    }
}

IconId icon_rb(bool gamepad, GamepadKind kind) noexcept
{
    if (!gamepad) return IconId::KeyE;
    switch (kind) {
    case GamepadKind::playstation: return IconId::PsR1;
    case GamepadKind::nintendo: return IconId::SwitchR;
    default: return IconId::XboxRb;
    }
}

struct SettingsLayout {
    float w = 0.f, h = 0.f, s = 1.f;
    float left_x = 0.f, right_margin = 0.f, col_w = 0.f;
    float title_y = 0.f;
    float tab_y = 0.f, tab_h = 0.f, tab_w = 0.f, tab_gap = 0.f, bumper_sz = 0.f;
    float list_top = 0.f, row_h = 0.f, sec_h = 0.f, sec_gap = 0.f;
    float desc_x = 0.f, desc_w = 0.f;

    SettingsLayout(float vw, float vh) noexcept : w(vw), h(vh), s(vh / 1080.f)
    {
        left_x = std::round(w * 0.022f);
        right_margin = std::round(w * 0.978f);
        col_w = std::round(w * 0.37f);
        title_y = std::round(26.f * s);
        tab_y = std::round(74.f * s);
        tab_h = std::round(32.f * s);
        tab_w = std::round(142.f * s);
        tab_gap = std::round(6.f * s);
        bumper_sz = std::round(26.f * s);
        list_top = std::round(tab_y + tab_h + 62.f * s);
        row_h = std::round(56.f * s);
        sec_h = std::round(38.f * s);
        sec_gap = std::round(22.f * s);
        desc_x = std::round(left_x + col_w + 58.f * s);
        desc_w = std::max(100.f, right_margin - desc_x - 24.f * s);
    }
};

struct SettingsPaintView {
    uint8_t tab = 0;
    std::size_t row = 0;
    bool gamepad = false;
    GamepadKind pad_kind = GamepadKind::xbox;
    bool dirty_restart = false;
    bool save_failed = false;
    SettingsValues values{};
};

void format_cycle_value(char* buf, std::size_t buf_len, const char* vlabel) noexcept
{
    std::snprintf(buf, buf_len, "<  %s  >", vlabel ? vlabel : "");
}

float cycle_decrement_boundary(const vise_draw_api_v1& d, float val_right, float s,
                               const char* vlabel) noexcept
{
    char full_buf[48]{};
    format_cycle_value(full_buf, sizeof(full_buf), vlabel);
    const float font_px = 18.f * s;
    if (d.measure_text_px) {
        float full_w = 0.f;
        float full_h = 0.f;
        const std::string_view full_sv(full_buf);
        d.measure_text_px(d.ctx, {full_sv.data(), full_sv.size()}, font_px,
                          VISE_TEXT_WEIGHT_SEMIBOLD, &full_w, &full_h);
        if (full_w > 0.f) {
            float chevron_w = 0.f;
            float chevron_h = 0.f;
            constexpr std::string_view chev("<  ");
            d.measure_text_px(d.ctx, {chev.data(), chev.size()}, font_px,
                              VISE_TEXT_WEIGHT_SEMIBOLD, &chevron_w, &chevron_h);
            const float left_edge = val_right - full_w;
            const float hit_w = (chevron_w > 0.f) ? std::max(chevron_w + 8.f * s, full_w * 0.30f)
                                                  : (full_w * 0.35f);
            return left_edge + hit_w;
        }
    }
    return val_right - 72.f * s;
}

void paint_settings_page(const vise_draw_api_v1& d, const SettingsPaintView& view,
                         float alpha) noexcept
{
    const SettingsLayout L(d.viewport_width, d.viewport_height);
    const float s = L.s;

    // 1. Full-screen native Settings backdrop (4-corner diagonal plum gradient +
    //    crisp 3-palm silhouette when loaded; vertical plum gradient fallback).
    const bool drew_native_backdrop =
        d.size >= offsetof(vise_draw_api_v1, draw_game_backdrop) + sizeof(d.draw_game_backdrop) &&
        d.draw_game_backdrop != nullptr &&
        d.draw_game_backdrop(d.ctx, 0u, 0.f, 0.f, L.w, L.h, 1.f, 1.f, 1.f, alpha) != 0;
    if (!drew_native_backdrop) {
        d.draw_rect_gradient(d.ctx, 0.f, 0.f, L.w, L.h,
                             0.486f, 0.255f, 0.467f, alpha,
                             0.298f, 0.149f, 0.341f, alpha,
                             VISE_GRADIENT_VERTICAL);
    }

    const auto text = [&](float x, float y, std::string_view str, float size_px, int weight,
                          float r, float g, float b, float a, int align = VISE_TEXT_ALIGN_LEFT) {
        const vise_str_view_t v{str.data(), str.size()};
        d.draw_text_px(d.ctx, x, y, v, std::max(1.f, std::round(size_px)), weight,
                       r, g, b, a, align);
    };

    // 2. Top-left header ("VISE SETTINGS") + version tag.
    text(L.left_x, L.title_y, "VISE SETTINGS", 30.f * s, VISE_TEXT_WEIGHT_BOLD,
         0.98f, 0.97f, 0.99f, alpha);
    text(L.right_margin, L.title_y + 8.f * s, "VISE " VISE_RELEASE_VERSION_STR, 16.f * s,
         VISE_TEXT_WEIGHT_REGULAR, 0.86f, 0.78f, 0.89f, 0.78f * alpha, VISE_TEXT_ALIGN_RIGHT);

    // 3. Native compact tab bar directly beneath title with LB/RB (or Q/E) icons.
    float tx = L.left_x;
    (void)pause_icons::draw_icon(d, icon_lb(view.gamepad, view.pad_kind), tx,
                                 L.tab_y + (L.tab_h - L.bumper_sz) * 0.5f,
                                 L.bumper_sz, 0.96f, 0.95f, 0.98f, alpha);
    // Keep the tab positions aligned with mouse hit-testing even if the icon fails.
    tx += L.bumper_sz + 10.f * s;
    const char* tab_names[2] = {"GENERAL", "ADVANCED"};
    for (uint8_t t = 0; t < 2; ++t) {
        const bool active = (view.tab == t);
        if (active) {
            d.draw_rect(d.ctx, tx, L.tab_y, L.tab_w, L.tab_h, 0.98f, 0.98f, 1.0f, alpha, 0.f);
            text(tx + L.tab_w * 0.5f, L.tab_y + 6.f * s, tab_names[t], 17.f * s,
                 VISE_TEXT_WEIGHT_BOLD, 0.09f, 0.07f, 0.11f, alpha, VISE_TEXT_ALIGN_CENTER);
        } else {
            d.draw_rect(d.ctx, tx, L.tab_y, L.tab_w, L.tab_h, 1.f, 1.f, 1.f, 0.10f * alpha, 0.f);
            if (d.draw_rect_outline) {
                d.draw_rect_outline(d.ctx, tx, L.tab_y, L.tab_w, L.tab_h,
                                    1.f, 1.f, 1.f, 0.16f * alpha, 0.f, 1.f);
            }
            text(tx + L.tab_w * 0.5f, L.tab_y + 6.f * s, tab_names[t], 17.f * s,
                 VISE_TEXT_WEIGHT_SEMIBOLD, 0.94f, 0.90f, 0.96f, alpha, VISE_TEXT_ALIGN_CENTER);
        }
        tx += L.tab_w + L.tab_gap;
    }
    (void)pause_icons::draw_icon(d, icon_rb(view.gamepad, view.pad_kind), tx + 4.f * s,
                                 L.tab_y + (L.tab_h - L.bumper_sz) * 0.5f,
                                 L.bumper_sz, 0.96f, 0.95f, 0.98f, alpha);

    // 4. Left column: pure-white bold section headers + native hairline rows.
    const auto [rows, row_count] = tab_rows(view.tab);
    float cur_y = L.list_top;
    const float list_start_y = cur_y;

    for (std::size_t i = 0; i < row_count; ++i) {
        const auto& def = rows[i];
        if (def.section != nullptr) {
            if (i > 0)
                cur_y += L.sec_gap;
            text(L.left_x, cur_y + 4.f * s, def.section, 20.f * s,
                 VISE_TEXT_WEIGHT_BOLD, 0.98f, 0.97f, 0.99f, alpha);
            cur_y += L.sec_h;
        }
        const bool selected = (i == view.row);
        if (selected) {
            draw_selected_row_bar(d, L.left_x, cur_y, L.col_w, L.row_h, alpha);
        } else {
            d.draw_rect(d.ctx, L.left_x, cur_y + L.row_h - 1.f, L.col_w, 1.f,
                        1.f, 1.f, 1.f, 0.14f * alpha, 0.f);
        }

        const float fg_r = selected ? 0.09f : 0.94f;
        const float fg_g = selected ? 0.07f : 0.90f;
        const float fg_b = selected ? 0.11f : 0.96f;
        const float label_px = std::round(20.f * s);
        text(L.left_x + 16.f * s, cur_y + (L.row_h - label_px) * 0.46f, def.label, label_px,
             selected ? VISE_TEXT_WEIGHT_SEMIBOLD : VISE_TEXT_WEIGHT_REGULAR,
             fg_r, fg_g, fg_b, alpha);

        const float val_right = L.left_x + L.col_w - 16.f * s;
        if (!def.is_cycle) {
            const bool on = get_bool_setting(view.values, def.key);
            const float pw = std::round(48.f * s);
            const float ph = std::round(24.f * s);
            draw_pill_toggle(d, val_right - pw, cur_y + (L.row_h - ph) * 0.5f, pw, ph,
                             on, selected, alpha);
            text(val_right - pw - 12.f * s, cur_y + (L.row_h - 16.f * s) * 0.48f,
                 on ? "ON" : "OFF", 16.f * s, VISE_TEXT_WEIGHT_SEMIBOLD,
                 fg_r, fg_g, fg_b, (on ? 0.95f : 0.68f) * alpha, VISE_TEXT_ALIGN_RIGHT);
        } else {
            const char* vlabel = get_cycle_label(view.values, def.key);
            char buf[48]{};
            format_cycle_value(buf, sizeof(buf), vlabel);
            text(val_right, cur_y + (L.row_h - 18.f * s) * 0.46f, buf, 18.f * s,
                 VISE_TEXT_WEIGHT_SEMIBOLD, fg_r, fg_g, fg_b, alpha, VISE_TEXT_ALIGN_RIGHT);
        }
        cur_y += L.row_h;
    }

    // Native bottom-left row counter ("1 / 5") matching the Settings screen.
    if (row_count > 0) {
        char counter[24]{};
        std::snprintf(counter, sizeof(counter), "%zu  /  %zu", view.row + 1, row_count);
        text(L.left_x, cur_y + 26.f * s, counter, 17.f * s, VISE_TEXT_WEIGHT_SEMIBOLD,
             0.90f, 0.84f, 0.93f, 0.85f * alpha);
    }

    // Subtle vertical divider / scroll bar track to the right of the left column.
    const float track_h = std::max(L.h * 0.54f, cur_y - list_start_y);
    d.draw_rect(d.ctx, L.left_x + L.col_w + 18.f * s, list_start_y, std::max(2.f, 3.f * s),
                track_h, 1.f, 1.f, 1.f, 0.22f * alpha, 1.5f * s);

    // 5. Right description panel (open over the warm plum-magenta backdrop).
    const float desc_top = list_start_y + 4.f * s;
    if (view.row < row_count) {
        const auto& sel = rows[view.row];
        text(L.desc_x, desc_top, sel.label, 28.f * s, VISE_TEXT_WEIGHT_BOLD,
             0.98f, 0.97f, 0.99f, alpha);
        // Signature coral-pink accent rule under selected option title.
        d.draw_rect_gradient(d.ctx, L.desc_x, desc_top + 40.f * s, std::min(320.f * s, L.desc_w),
                             std::max(1.5f, 2.f * s),
                             0.937f, 0.459f, 0.663f, 0.88f * alpha,
                             0.937f, 0.459f, 0.663f, 0.0f,
                             VISE_GRADIENT_HORIZONTAL);
        draw_wrapped_text(d, L.desc_x, desc_top + 58.f * s, L.desc_w, sel.description,
                          19.f * s, 29.f * s, 0.92f, 0.86f, 0.95f, alpha);

        const float badge_y = desc_top + 196.f * s;
        const char* badge_txt = sel.live ? "APPLIES IMMEDIATELY" : "APPLIES ON NEXT LAUNCH";
        if (sel.live) {
            d.draw_rect(d.ctx, L.desc_x, badge_y, 214.f * s, 30.f * s,
                        0.16f, 0.72f, 0.48f, 0.26f * alpha, 4.f * s);
            text(L.desc_x + 12.f * s, badge_y + 7.f * s, badge_txt, 14.f * s,
                 VISE_TEXT_WEIGHT_BOLD, 0.64f, 0.98f, 0.78f, alpha);
        } else {
            d.draw_rect(d.ctx, L.desc_x, badge_y, 236.f * s, 30.f * s,
                        0.937f, 0.459f, 0.663f, 0.24f * alpha, 4.f * s);
            text(L.desc_x + 12.f * s, badge_y + 7.f * s, badge_txt, 14.f * s,
                 VISE_TEXT_WEIGHT_BOLD, 1.0f, 0.80f, 0.88f, alpha);
        }
    }

    if (view.save_failed) {
        text(L.left_x, L.h - 46.f * s, "Failed to save vise.ini - changes are still pending.",
             16.f * s, VISE_TEXT_WEIGHT_SEMIBOLD, 1.0f, 0.56f, 0.56f, alpha);
    } else if (view.dirty_restart) {
        text(L.left_x, L.h - 46.f * s, "Saved to vise.ini - restart the game for next-launch options to take effect.",
             16.f * s, VISE_TEXT_WEIGHT_REGULAR, 1.0f, 0.82f, 0.88f, alpha);
    } else {
        text(L.left_x, L.h - 46.f * s, "Changes are saved automatically to vise.ini.",
             16.f * s, VISE_TEXT_WEIGHT_REGULAR, 0.86f, 0.78f, 0.90f, 0.78f * alpha);
    }

    // 6. Bottom-right footer with smart Kenney CC0 button icons.
    const float footer_cy = L.h - 38.f * s;
    float rx = L.right_margin;
    draw_footer_prompt(d, rx, footer_cy, s, "BACK",
                       icon_back(view.gamepad, view.pad_kind), "ESC", alpha);
    const bool sel_cycle = (view.row < row_count && rows[view.row].is_cycle);
    if (sel_cycle) {
        draw_footer_prompt(d, rx, footer_cy, s, "CHANGE",
                           icon_lr(view.gamepad, view.pad_kind), "A/D", alpha);
    } else {
        draw_footer_prompt(d, rx, footer_cy, s, "TOGGLE",
                           icon_accept(view.gamepad, view.pad_kind), "ENTER", alpha);
    }
}
} // namespace

bool Core::capture_pause_input(uint32_t vk, bool pressed, int wheel_delta) noexcept
{
    if (!plugins_open_)
        return false;
    uint32_t button = 0;
    switch (vk) {
    case 0: break; // wheel
    case 0x26: case 'W': button = Input::up; break;
    case 0x28: case 'S': button = Input::down; break;
    case 0x25: case 'A': button = Input::left; break;
    case 0x27: case 'D': button = Input::right; break;
    case 'Q': button = Input::lb; break;
    case 'E': button = Input::rb; break;
    case 0x0D: case 0x20: button = Input::accept; break;
    case 0x01: button = Input::click; break;
    case 0x02: case 0x08: case 0x1B: button = Input::back; break;
    default: return false;
    }
    std::scoped_lock lock(pause_mutex_);
    if (!plugins_open_)
        return false;
    if (pressed)
        plugins_.pending |= button;
    plugins_.wheel += wheel_delta;
    return true;
}

void Core::tick_pause_plugins_native_return(bool native_page_open, uint64_t now_ms) noexcept
{
    if (!plugins_native_return_armed_.load(std::memory_order_acquire))
        return;
    std::scoped_lock lock(pause_mutex_);
    if (!plugins_native_return_armed_.load(std::memory_order_acquire))
        return;
    const auto disarm = [&]() noexcept {
        plugins_native_return_armed_.store(false, std::memory_order_release);
        plugins_transition_mask_.store(false, std::memory_order_release);
        plugins_.native_return_seen_open = false;
        plugins_.native_return_closed_at = 0u;
    };
    if (plugins_open_.load(std::memory_order_relaxed)) {
        disarm();
        return;
    }
    // Native Settings is currently open on top of the Pause Menu (which hides the
    // main Pause list so pause_is_open() is false while Settings is on screen).
    const bool pause_open =
        !pause_backend_.is_pause_open || pause_backend_.is_pause_open(pause_backend_.user);
    if (native_page_open) {
        plugins_.native_return_seen_open = true;
        plugins_.native_return_closed_at = 0u;
        // Keep the frozen VISE Plugins sidebar painted until the title actually hides
        // the Pause Menu and puts the Settings screen on screen (avoids a 1-3 frame
        // blip of the underlying Pause Menu while fill_tabs/fade-in finishes).
        if (!pause_open ||
            (now_ms >= plugins_.native_return_at && now_ms - plugins_.native_return_at > 600u)) {
            plugins_transition_mask_.store(false, std::memory_order_release);
        }
        return;
    }
    if (!plugins_.native_return_seen_open) {
        if (plugins_child_active_.load(std::memory_order_acquire) ||
            (now_ms >= plugins_.native_return_at && now_ms - plugins_.native_return_at > 2500u)) {
            disarm();
        }
        return;
    }
    // Native Settings page just closed: wait briefly for the title to pop Settings
    // and reveal the Pause Menu again, then immediately re-open VISE Plugins.
    if (plugins_child_active_.load(std::memory_order_acquire)) {
        disarm();
        return;
    }
    if (!pause_open) {
        if (plugins_.native_return_closed_at == 0u) {
            plugins_.native_return_closed_at = now_ms;
        } else if (now_ms >= plugins_.native_return_closed_at &&
                   now_ms - plugins_.native_return_closed_at > 600u) {
            disarm();
        }
        return;
    }
    const bool return_to_settings = plugins_.native_return_settings;
    disarm();
    if (plugins_row_ != 0u && pause_backend_.plugins_ready && pause_backend_.plugins_ready()) {
        if (open_plugins_locked(true) == VISE_OK)
            plugins_.settings_selected = return_to_settings;
    }
}

void Core::render_pause_plugins_backdrop(const vise_draw_api_v1& draw) noexcept
{
    bool draw_frozen_list = false;
    PageView page{};
    {
        std::scoped_lock lock(pause_mutex_);
        const bool child = plugins_child_active_.load(std::memory_order_relaxed);
        const bool mask = plugins_transition_mask_.load(std::memory_order_relaxed);
        if (!child && !mask)
            return;
        // For a legacy overlay child, stop drawing when the pause menu closes.
        // For the native Settings transition mask (mask && !child), keep painting
        // the frozen VISE Plugins sidebar even while pause_is_open() flips false
        // during the title's 2-4 frame fade-out until Settings actually renders.
        if (child && pause_backend_.is_pause_open &&
            !pause_backend_.is_pause_open(pause_backend_.user))
            return;
        if (mask && !child) {
            const auto& state = plugins_;
            const bool has_settings =
                (vise_settings_backend_.read != nullptr && vise_settings_backend_.write != nullptr);
            const std::size_t max_rows = has_settings ? visible_rows_with_settings : visible_rows;
            std::array<const PauseSlot*, pause_capacity> items{};
            const auto* selected = find_pause_locked(state.selection);
            for (const auto& slot : pause_slots_) {
                if (slot.backend_row_id != plugins_row_ || !slot.owner ||
                    slot.owner->state_.load() != Plugin::State::running)
                    continue;
                if (&slot == selected)
                    page.selected = page.count;
                items[page.count++] = &slot;
            }
            page.first = state.first;
            if (page.count > 0u) {
                const auto end = std::max(page.count, max_rows) - max_rows;
                page.first = std::min({page.first, page.selected, end});
                if (page.selected >= page.first + max_rows)
                    page.first = page.selected + 1u - max_rows;
            } else {
                page.first = 0u;
            }
            page.gamepad = state.gamepad;
            page.settings_selected = state.settings_selected && has_settings;
            page.has_settings = has_settings;
            for (std::size_t i = 0u; i < max_rows && page.first + i < page.count; ++i) {
                const auto& slot = *items[page.first + i];
                page.labels[i] = {slot.label, slot.label_len};
            }
            draw_frozen_list = (page.count > 0u || has_settings);
        }
    }
    if (!draw.draw_rect_gradient || draw.viewport_width <= 0 || draw.viewport_height <= 0)
        return;
    const Layout layout(draw.viewport_width, draw.viewport_height);
    if (draw_frozen_list && draw.draw_rect && draw.draw_text_px) {
        paint(draw, layout, page, 1.f);
        return;
    }
    backdrop(draw, layout);
}

void Core::render_pause_plugins(const vise_draw_api_v1& draw, PauseInput input,
                                uint64_t now) noexcept
{
    PageView page{};
    SettingsPaintView settings_view{};
    bool draw_settings = false;
    ViseSettingsBackend settings_backend{};
    SettingsValues pending_write{};
    bool do_write = false;

    std::unique_lock lock(pause_mutex_);
    if (!plugins_open_)
        return;
    const auto& backend = pause_backend_;
    settings_backend = vise_settings_backend_;
    const bool has_settings = (settings_backend.read != nullptr && settings_backend.write != nullptr);
    const auto close = [&](bool focus) {
        if (backend.set_page_active &&
            backend.set_page_active(backend.user, plugins_row_, false, focus) != VISE_OK)
            return false;
        plugins_open_ = false;
        plugins_.settings_open = false;
        pause_icons::release_canvases(draw);
        return true;
    };
    if (backend.is_pause_open && !backend.is_pause_open(backend.user)) {
        (void)close(false);
        plugins_open_ = false;
        plugins_.settings_open = false;
        return;
    }
    if (!draw.draw_rect || !draw.draw_rect_gradient || !draw.draw_text_px ||
        draw.viewport_width <= 0 || draw.viewport_height <= 0) {
        close(true);
        return;
    }
    auto& state = plugins_;
    std::array<const PauseSlot*, pause_capacity> items{};
    const auto* selected = find_pause_locked(state.selection);
    for (const auto& slot : pause_slots_) {
        if (slot.backend_row_id != plugins_row_ || !slot.owner ||
            slot.owner->state_.load() != Plugin::State::running)
            continue;
        if (&slot == selected)
            page.selected = page.count;
        items[page.count++] = &slot;
    }
    if (!page.count && !has_settings) {
        close(true);
        return;
    }

    const auto held = input.held | input.pad;
    if (!state.started) {
        state.started = true;
        state.opened_at = now;
        state.previous = held; // The opening Accept or returning Back may still be held.
        state.x = input.x;
        state.y = input.y;
        if (held || input.pad_connected) {
            state.gamepad = (input.pad != 0) || (input.pad_connected && input.held == 0);
            state.pad_kind = input.pad_kind;
        }
    }
    auto pressed = (held | std::exchange(state.pending, 0u)) & ~state.previous;
    state.previous = held;
    const bool moved = input.x != state.x || input.y != state.y;
    state.x = input.x;
    state.y = input.y;
    if (input.pad != 0) {
        state.gamepad = true;
        state.pad_kind = input.pad_kind;
    } else if ((pressed & input.held) != 0 || moved || state.wheel != 0) {
        state.gamepad = false;
    } else if (input.pad_connected && state.gamepad) {
        state.pad_kind = input.pad_kind;
    }

    // ---- Full-screen VISE SETTINGS page mode --------------------------------
    if (state.settings_open) {
        const float enter = std::clamp(static_cast<float>(now - state.settings_opened_at) / 140.f, 0.f, 1.f);
        const float ease = 1.f - (1.f - enter) * (1.f - enter) * (1.f - enter);
        const auto [rows, row_count] = tab_rows(state.settings_tab);
        if (state.settings_row >= row_count)
            state.settings_row = 0;

        const auto direction = held & (Input::up | Input::down);
        uint32_t move = pressed & (Input::up | Input::down);
        if (direction != state.repeat) {
            state.repeat = direction;
            state.repeat_at = now + 320;
        } else if (direction && now >= state.repeat_at) {
            move = direction;
            state.repeat_at = now + 90;
        }
        state.wheel = 0;

        const bool click = (pressed & Input::click) != 0;
        const SettingsLayout L(draw.viewport_width, draw.viewport_height);

        // Mouse tab hit-testing (use the layout from the previous painted frame).
        if (click) {
            float tx = L.left_x + L.bumper_sz + 10.f * L.s;
            for (uint8_t t = 0; t < 2; ++t) {
                const Rect tr{tx, L.tab_y, L.tab_w, L.tab_h};
                if (tr.contains(input)) {
                    state.settings_tab = t;
                    state.settings_row = 0;
                    break;
                }
                tx += L.tab_w + L.tab_gap;
            }
        }

        const auto tab_press = pressed & (Input::lb | Input::rb);
        if (tab_press) {
            // SDL and XInput can report the same bumper on successive frames.
            // Q/E share the action bits but are independent keyboard presses.
            const bool bumper = (tab_press & input.pad) != 0 && !(tab_press & input.held);
            if (!bumper || now >= state.settings_tab_at) {
                state.settings_tab = (state.settings_tab == 0) ? 1 : 0;
                state.settings_row = 0;
                if (bumper) state.settings_tab_at = now + 180;
            }
        } else if (move == Input::up) {
            state.settings_row = (state.settings_row + row_count - 1) % row_count;
        } else if (move == Input::down) {
            state.settings_row = (state.settings_row + 1) % row_count;
        }

        // Mouse row hover & click hit-testing.
        bool clicked_row = false;
        if (moved || click) {
            const auto [cur_rows, cur_count] = tab_rows(state.settings_tab);
            float cy = L.list_top;
            for (std::size_t i = 0; i < cur_count; ++i) {
                if (cur_rows[i].section != nullptr) {
                    if (i > 0)
                        cy += L.sec_gap;
                    cy += L.sec_h;
                }
                const Rect rr{L.left_x, cy, L.col_w, L.row_h};
                if (rr.contains(input)) {
                    state.settings_row = i;
                    clicked_row = click;
                    break;
                }
                cy += L.row_h;
            }
        }

        if (pressed & Input::back) {
            state.settings_open = false;
            state.settings_selected = true;
            state.from_child = true;
            state.opened_at = now;
            state.repeat = 0;
            // Consume Back (and any other presses from this frame) so falling
            // through to paint the sidebar never closes VISE Plugins on the same press.
            pressed = 0;
            pause_icons::release_canvases(draw);
        } else {
            const auto [cur_rows, cur_count] = tab_rows(state.settings_tab);
            if (state.settings_row < cur_count) {
                const auto& sel = cur_rows[state.settings_row];
                int delta = 0;
                if (pressed & Input::left) {
                    delta = -1;
                } else if ((pressed & Input::right) || (pressed & Input::accept)) {
                    delta = 1;
                } else if (clicked_row) {
                    if (sel.is_cycle) {
                        const char* vlabel = get_cycle_label(state.settings_values, sel.key);
                        const float val_right = L.left_x + L.col_w - 16.f * L.s;
                        const float val_mid = cycle_decrement_boundary(draw, val_right, L.s, vlabel);
                        const float val_left = val_right - 150.f * L.s;
                        delta = (input.x >= val_left && input.x < val_mid) ? -1 : 1;
                    } else {
                        delta = 1;
                    }
                }
                if (delta != 0 && apply_setting_delta(state.settings_values, sel.key, delta)) {
                    if (!sel.live)
                        state.settings_dirty_restart = true;
                    pending_write = state.settings_values;
                    do_write = (settings_backend.write != nullptr);
                }
            }
            settings_view.tab = state.settings_tab;
            settings_view.row = state.settings_row;
            settings_view.gamepad = state.gamepad;
            settings_view.pad_kind = state.pad_kind;
            settings_view.dirty_restart = state.settings_dirty_restart;
            settings_view.save_failed = state.settings_save_failed;
            settings_view.values = state.settings_values;
            draw_settings = true;
        }
        if (draw_settings) {
            lock.unlock();
            if (do_write) {
                const bool saved = settings_backend.write(settings_backend.user, pending_write);
                lock.lock();
                state.settings_save_failed = !saved;
                settings_view.save_failed = state.settings_save_failed;
                lock.unlock();
            }
            paint_settings_page(draw, settings_view, ease);
            return;
        }
    }

    // ---- Left-sidebar VISE PLUGINS list mode --------------------------------
    const float enter_ms = state.from_child ? 90.f : 140.f;
    const float enter = std::clamp(static_cast<float>(now - state.opened_at) / enter_ms, 0.f, 1.f);
    float ease = 1.f - (1.f - enter) * (1.f - enter) * (1.f - enter);
    if (state.closing) {
        // Keep consuming the original press until release, even during a long hold.
        if (held & (Input::back | Input::click))
            state.closing_at = now;
        const float t = std::min(1.f, static_cast<float>(now - state.closing_at) / 120.f);
        if (t >= 1.f) {
            if (close(true))
                return;
            state.closing = false;
        } else {
            ease *= 1.f - t * t * (3.f - 2.f * t);
        }
    }
    const Layout layout(draw.viewport_width, draw.viewport_height);
    const std::size_t max_rows = has_settings ? visible_rows_with_settings : visible_rows;
    const auto keep_visible = [&] {
        if (page.count == 0) {
            state.first = 0;
            return;
        }
        const auto end = std::max(page.count, max_rows) - max_rows;
        state.first = std::min({state.first, page.selected, end});
        if (page.selected >= state.first + max_rows)
            state.first = page.selected + 1 - max_rows;
    };
    if (page.count == 0 && has_settings)
        state.settings_selected = true;
    keep_visible();
    if (!state.closing) {
        const auto direction = held & (Input::up | Input::down);
        uint32_t move = pressed & (Input::up | Input::down);
        if (direction != state.repeat) {
            state.repeat = direction;
            state.repeat_at = now + 320;
        } else if (direction && now >= state.repeat_at) {
            move = direction;
            state.repeat_at = now + 90;
        }
        const int wheel = state.wheel / 120;
        state.wheel %= 120;
        bool accept = (pressed & Input::accept) != 0;
        const bool click = (pressed & Input::click) != 0;
        const auto shown = page.count > state.first ? std::min(max_rows, page.count - state.first) : 0u;
        const Rect active_list{layout.list.x, layout.list.y, layout.list.w,
                               static_cast<float>(shown) * layout.row_h};
        if (wheel && page.count > 0) {
            state.settings_selected = false;
            const int index = std::clamp(static_cast<int>(page.selected) - wheel,
                                         0, static_cast<int>(page.count) - 1);
            page.selected = static_cast<std::size_t>(index);
        } else if (move == Input::up) {
            if (has_settings && !state.settings_selected && page.selected == 0) {
                state.settings_selected = true;
            } else if (state.settings_selected && page.count > 0) {
                state.settings_selected = false;
                page.selected = page.count - 1;
            } else if (page.count > 0) {
                page.selected = (page.selected + page.count - 1) % page.count;
            }
        } else if (move == Input::down) {
            if (has_settings && !state.settings_selected && page.count > 0 &&
                page.selected + 1 == page.count) {
                state.settings_selected = true;
            } else if (state.settings_selected && page.count > 0) {
                state.settings_selected = false;
                page.selected = 0;
            } else if (page.count > 0) {
                page.selected = (page.selected + 1) % page.count;
            }
        } else if ((moved || click) && has_settings && layout.settings_row.contains(input)) {
            state.settings_selected = true;
            accept = click;
        } else if ((moved || click) && active_list.contains(input)) {
            const auto index = state.first + static_cast<std::size_t>(
                (input.y - layout.list.y) / layout.row_h);
            if (index < page.count) {
                state.settings_selected = false;
                page.selected = index;
                accept = click;
            }
        }
        keep_visible();
        if (page.count > 0 && !state.settings_selected) {
            const auto& chosen = *items[page.selected];
            state.selection = pause_handle_for_slot(chosen);
        }
        const bool click_outside = click && input.x > layout.sidebar_w;
        if ((pressed & Input::back) || click_outside) {
            state.closing = true;
            state.closing_at = now;
        } else if (accept && state.settings_selected && has_settings) {
            if (settings_backend.open_native != nullptr) {
                page.first = state.first;
                page.gamepad = state.gamepad;
                page.settings_selected = true;
                page.has_settings = true;
                for (std::size_t i = 0; i < max_rows && page.first + i < page.count; ++i) {
                    const auto& slot = *items[page.first + i];
                    page.labels[i] = {slot.label, slot.label_len};
                }
                if (close(false)) {
                    state.native_return_seen_open = false;
                    state.native_return_settings = true;
                    state.native_return_at = now;
                    state.native_return_closed_at = 0u;
                    plugins_native_return_armed_.store(true, std::memory_order_release);
                    plugins_transition_mask_.store(true, std::memory_order_release);
                    lock.unlock();
                    if (settings_backend.open_native(settings_backend.user)) {
                        paint(draw, layout, page, 1.f);
                        return;
                    }
                    lock.lock();
                    plugins_native_return_armed_.store(false, std::memory_order_release);
                    plugins_transition_mask_.store(false, std::memory_order_release);
                    plugins_open_.store(true, std::memory_order_release);
                    if (pause_backend_.set_page_active) {
                        const auto row = plugins_row_;
                        lock.unlock();
                        (void)pause_backend_.set_page_active(pause_backend_.user, row, true, false);
                        lock.lock();
                    }
                    const bool pause_still_open =
                        !pause_backend_.is_pause_open ||
                        pause_backend_.is_pause_open(pause_backend_.user);
                    if (!pause_still_open) {
                        lock.unlock();
                        paint(draw, layout, page, 1.f);
                        return;
                    }
                } else {
                    lock.unlock();
                    paint(draw, layout, page, 1.f);
                    return;
                }
            }
            state.settings_open = true;
            state.settings_opened_at = now;
            state.settings_tab_at = 0;
            state.settings_tab = 0;
            state.settings_row = 0;
            state.repeat = 0;
            if (!state.settings_save_failed) {
                SettingsValues loaded{};
                lock.unlock();
                settings_backend.read(settings_backend.user, &loaded);
                lock.lock();
                state.settings_values = loaded;
            }
            state.settings_loaded = true;
            settings_view.tab = state.settings_tab;
            settings_view.row = state.settings_row;
            settings_view.gamepad = state.gamepad;
            settings_view.pad_kind = state.pad_kind;
            settings_view.dirty_restart = state.settings_dirty_restart;
            settings_view.save_failed = state.settings_save_failed;
            settings_view.values = state.settings_values;
            lock.unlock();
            paint_settings_page(draw, settings_view, 0.25f);
            return;
        } else if (accept && page.count > 0) {
            // Release native ownership before the plugin activates its own page.
            page.first = state.first;
            page.gamepad = state.gamepad;
            page.settings_selected = false;
            page.has_settings = has_settings;
            for (std::size_t i = 0; i < max_rows && page.first + i < page.count; ++i) {
                const auto& slot = *items[page.first + i];
                page.labels[i] = {slot.label, slot.label_len};
            }
            const auto handle = state.selection;
            if (!close(false))
                return;
            state.native_return_seen_open = false;
            state.native_return_settings = false;
            state.native_return_at = now;
            state.native_return_closed_at = 0u;
            plugins_native_return_armed_.store(true, std::memory_order_release);
            plugins_transition_mask_.store(true, std::memory_order_release);
            lock.unlock();
            // Keep the frozen VISE Plugins sidebar visible until the destination
            // native Settings screen replaces the Pause Menu (no pause-menu blip).
            paint(draw, layout, page, 1.f);
            (void)dispatch_pause_select(handle);
            const bool pending_native = pause_backend_.is_native_settings_open &&
                                        pause_backend_.is_native_settings_open(pause_backend_.user);
            if (!pending_native) {
                plugins_transition_mask_.store(false, std::memory_order_release);
                if (!plugins_child_active_.load(std::memory_order_acquire))
                    plugins_native_return_armed_.store(false, std::memory_order_release);
            }
            return;
        }
    }
    page.first = state.first;
    page.gamepad = state.gamepad;
    page.settings_selected = state.settings_selected && has_settings;
    page.has_settings = has_settings;
    for (std::size_t i = 0; i < max_rows && page.first + i < page.count; ++i) {
        const auto& slot = *items[page.first + i];
        page.labels[i] = {slot.label, slot.label_len};
    }
    lock.unlock();
    paint(draw, layout, page, ease);
}
} // namespace vise::offline
