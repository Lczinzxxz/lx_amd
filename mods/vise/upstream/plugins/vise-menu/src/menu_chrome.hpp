#pragma once

// Accent chrome for the five VISE menu palettes.
//
// Kerosene 0.13.5 Theme Studio restyles every widget from a theme file.
// VISE already has those colours: ThemeSource plus derive_banner_colors().
// This bakes the same accent into the parts the menu actually draws (rows,
// the selected row, toggles, the slider, the footer, the description, the
// scrollbar) and keeps a short undo stack for the three knobs a player
// would drag: corner, glow, and how far the accent lifts toward white or
// black. A fresh studio matches today's square menu. menu_ui.cpp is the
// consumer; it is not wired here.

#include "menu_banner.hpp"

#include <array>
#include <cmath>
#include <cstddef>
#include <cstdint>

namespace vise_menu {
namespace chrome {

inline constexpr float kCornerPxMax = 8.0f;
inline constexpr float kGlowAlphaMax = 160.0f;
inline constexpr float kGlowAlphaDefault = 88.0f;
inline constexpr int kHistory = 32;

struct PartStyle {
    banner::Rgba fill{};
    banner::Rgba fill_end{};
    banner::Rgba border{};
    banner::Rgba text{};
    banner::Rgba glow{};
    float corner_px = 0.0f;
};

struct MenuChrome {
    PartStyle banner{};
    PartStyle row{};
    PartStyle row_selected{};
    PartStyle toggle_on{};
    PartStyle slider_fill{};
    PartStyle footer{};
    PartStyle description{};
    PartStyle scrollbar{};
};

struct ChromeKnobs {
    float corner_px = 0.0f;
    float glow_alpha = kGlowAlphaDefault;
    float accent_lift = 0.0f;
};

enum class ChromeKnob : std::uint8_t { Corner, Glow, AccentLift };

// lift > 0 mixes accent-driven colours toward white, lift < 0 toward black.
// Header and footer blocks stay put so Classic, Vice Dusk, Crimson, Emerald
// and Midnight keep their identity. NaN and 0 leave the palette alone.
[[nodiscard]] constexpr banner::ThemeSource lift_theme_accent(banner::ThemeSource src,
                                                              float lift) noexcept {
    if (!(lift > 0.0f) && !(lift < 0.0f)) {
        return src;
    }
    const float mag = lift > 0.0f ? lift : -lift;
    const float t = mag > 1.0f ? 1.0f : mag;
    const banner::Rgba toward = lift > 0.0f ? banner::Rgba{255, 255, 255, 255}
                                            : banner::Rgba{0, 0, 0, 255};
    const std::uint8_t accent_a = src.accent.a;
    const std::uint8_t dim_a = src.accent_dim.a;
    const std::uint8_t on_a = src.toggle_on.a;
    const std::uint8_t sel_a = src.toggle_on_sel.a;
    src.accent = banner::mix(src.accent, toward, t);
    src.accent.a = accent_a;
    src.accent_dim = banner::mix(src.accent_dim, toward, t * 0.5f);
    src.accent_dim.a = dim_a;
    src.toggle_on = banner::mix(src.toggle_on, toward, t * 0.35f);
    src.toggle_on.a = on_a;
    src.toggle_on_sel = banner::mix(src.toggle_on_sel, toward, t * 0.35f);
    src.toggle_on_sel.a = sel_a;
    return src;
}

[[nodiscard]] constexpr MenuChrome derive_menu_chrome(banner::ThemeSource src,
                                                      ChromeKnobs knobs = {}) noexcept {
    src = lift_theme_accent(src, knobs.accent_lift);

    float corner = knobs.corner_px;
    if (!(corner > 0.0f)) {
        corner = 0.0f;
    } else if (corner > kCornerPxMax) {
        corner = kCornerPxMax;
    }
    float glow = knobs.glow_alpha;
    if (!(glow > 0.0f)) {
        glow = 0.0f;
    } else if (glow > kGlowAlphaMax) {
        glow = kGlowAlphaMax;
    }
    const int glow_a = static_cast<int>(glow + 0.5f);

    const banner::Rgba ink{246, 248, 252, 255};
    const banner::Rgba black{0, 0, 0, 255};
    const banner::Rgba muted = banner::mix(ink, src.footer_bg, 0.45f);

    MenuChrome out{};
    out.banner.fill = src.header_tl;
    out.banner.fill_end = src.header_br;
    out.banner.border = banner::with_alpha(src.accent, 255);
    out.banner.text = ink;
    out.banner.glow = banner::with_alpha(src.accent, glow_a);
    out.banner.corner_px = 0.0f;

    out.row.fill = banner::mix(src.footer_bg, black, 0.15f);
    out.row.fill_end = out.row.fill;
    out.row.border = banner::with_alpha(src.accent, 0);
    out.row.text = ink;
    out.row.glow = banner::with_alpha(src.accent, 0);
    out.row.corner_px = corner;

    out.row_selected.fill = banner::mix(src.footer_bg, src.accent, 0.28f);
    out.row_selected.fill_end = banner::mix(src.footer_bg, src.accent, 0.12f);
    out.row_selected.border = banner::with_alpha(src.accent, 255);
    out.row_selected.text = ink;
    out.row_selected.glow = banner::with_alpha(src.accent, glow_a);
    out.row_selected.corner_px = corner;

    out.toggle_on.fill = src.toggle_on;
    out.toggle_on.fill_end = src.toggle_on_sel;
    out.toggle_on.border = banner::with_alpha(src.toggle_on, 255);
    out.toggle_on.text = ink;
    out.toggle_on.glow = banner::with_alpha(src.toggle_on, glow_a);
    out.toggle_on.corner_px = corner;

    out.slider_fill.fill = src.accent;
    out.slider_fill.fill_end = banner::mix(src.accent, ink, 0.25f);
    out.slider_fill.border = banner::with_alpha(src.accent, 180);
    out.slider_fill.text = ink;
    out.slider_fill.glow = banner::with_alpha(src.accent, 0);
    out.slider_fill.corner_px = corner;

    out.footer.fill = src.footer_bg;
    out.footer.fill_end = banner::mix(src.footer_bg, src.accent, 0.14f);
    out.footer.border = banner::with_alpha(src.accent, 255);
    out.footer.text = muted;
    out.footer.glow = banner::with_alpha(src.accent, 0);
    out.footer.corner_px = 0.0f;

    out.description.fill = banner::with_alpha(src.footer_bg, 0);
    out.description.fill_end = out.description.fill;
    out.description.border = banner::with_alpha(src.accent, 40);
    out.description.text = muted;
    out.description.glow = banner::with_alpha(src.accent, 0);
    out.description.corner_px = corner;

    out.scrollbar.fill = src.accent_dim;
    out.scrollbar.fill_end = banner::with_alpha(src.accent, 180);
    out.scrollbar.border = banner::with_alpha(src.accent, 0);
    out.scrollbar.text = ink;
    out.scrollbar.glow = banner::with_alpha(src.accent, 0);
    out.scrollbar.corner_px = 0.0f;
    return out;
}

// Player-facing knobs on top of one ThemeSource. Edits are absolute values.
// The stack keeps the last kHistory previous values; the oldest drops.
class ChromeStudio {
public:
    explicit ChromeStudio(banner::ThemeSource base = banner::theme_classic()) noexcept : base_(base) {}

    [[nodiscard]] const banner::ThemeSource& base() const noexcept { return base_; }
    [[nodiscard]] ChromeKnobs knobs() const noexcept {
        return ChromeKnobs{corner_, glow_, lift_};
    }

    [[nodiscard]] MenuChrome bake() const noexcept {
        return derive_menu_chrome(base_, knobs());
    }

    bool set_corner(float px) noexcept { return set(ChromeKnob::Corner, px); }
    bool set_glow(float alpha) noexcept { return set(ChromeKnob::Glow, alpha); }
    bool set_accent_lift(float lift) noexcept { return set(ChromeKnob::AccentLift, lift); }

    bool undo() noexcept { return transfer(undo_, undo_n_, redo_, redo_n_); }
    bool redo() noexcept { return transfer(redo_, redo_n_, undo_, undo_n_); }

    [[nodiscard]] int undo_depth() const noexcept { return undo_n_; }
    [[nodiscard]] int redo_depth() const noexcept { return redo_n_; }

private:
    struct Edit {
        ChromeKnob knob = ChromeKnob::Corner;
        float previous = 0.0f;
    };

    [[nodiscard]] static float clamp_knob(ChromeKnob knob, float value) noexcept {
        float clamped = 0.0f;
        switch (knob) {
            case ChromeKnob::Corner:
                if (value > 0.0f) {
                    clamped = value > kCornerPxMax ? kCornerPxMax : value;
                }
                break;
            case ChromeKnob::Glow:
                if (value > 0.0f) {
                    clamped = value > kGlowAlphaMax ? kGlowAlphaMax : value;
                }
                break;
            case ChromeKnob::AccentLift:
                if (value > 0.0f) {
                    clamped = value > 1.0f ? 1.0f : value;
                } else if (value < 0.0f) {
                    clamped = value < -1.0f ? -1.0f : value;
                }
                break;
        }
        return clamped;
    }

    [[nodiscard]] float& slot(ChromeKnob knob) noexcept {
        float* chosen = &corner_;
        switch (knob) {
            case ChromeKnob::Glow:
                chosen = &glow_;
                break;
            case ChromeKnob::AccentLift:
                chosen = &lift_;
                break;
            case ChromeKnob::Corner:
                break;
        }
        return *chosen;
    }

    static void push(std::array<Edit, kHistory>& buf, int& count, Edit edit) noexcept {
        if (count == kHistory) {
            for (int i = 1; i < kHistory; ++i) {
                buf[static_cast<std::size_t>(i - 1)] = buf[static_cast<std::size_t>(i)];
            }
            count = kHistory - 1;
        }
        buf[static_cast<std::size_t>(count)] = edit;
        ++count;
    }

    bool set(ChromeKnob knob, float value) noexcept {
        if (!std::isfinite(value)) {
            return false;
        }
        float& current = slot(knob);
        const float next = clamp_knob(knob, value);
        if (next == current) {
            return false;
        }
        push(undo_, undo_n_, Edit{knob, current});
        redo_n_ = 0;
        current = next;
        return true;
    }

    static bool transfer(std::array<Edit, kHistory>& from, int& from_n,
                         std::array<Edit, kHistory>& to, int& to_n,
                         ChromeStudio* self) noexcept {
        if (from_n <= 0 || self == nullptr) {
            return false;
        }
        const Edit edit = from[static_cast<std::size_t>(--from_n)];
        float& current = self->slot(edit.knob);
        push(to, to_n, Edit{edit.knob, current});
        current = clamp_knob(edit.knob, edit.previous);
        return true;
    }

    bool transfer(std::array<Edit, kHistory>& from, int& from_n, std::array<Edit, kHistory>& to,
                  int& to_n) noexcept {
        return transfer(from, from_n, to, to_n, this);
    }

    banner::ThemeSource base_{};
    float corner_ = 0.0f;
    float glow_ = kGlowAlphaDefault;
    float lift_ = 0.0f;
    std::array<Edit, kHistory> undo_{};
    std::array<Edit, kHistory> redo_{};
    int undo_n_ = 0;
    int redo_n_ = 0;
};

static_assert(derive_menu_chrome(banner::theme_classic()).row.corner_px == 0.0f);
static_assert(derive_menu_chrome(banner::theme_classic()).banner.corner_px == 0.0f);
static_assert(derive_menu_chrome(banner::theme_classic()).row_selected.border.r == 78);
static_assert(derive_menu_chrome(banner::theme_classic()).row_selected.border.b == 255);
static_assert(derive_menu_chrome(banner::theme_classic()).row_selected.glow.a == 88);
static_assert(derive_menu_chrome(banner::theme_crimson()).row_selected.border.r == 255);
static_assert(derive_menu_chrome(banner::theme_midnight()).row_selected.border.r == 240);

} // namespace chrome
} // namespace vise_menu
