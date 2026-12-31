#pragma once

#include <cmath>
#include <cstdint>
#include <optional>
#include <string_view>

namespace vise_menu {

// Used on the trainer tick only. The HUD receives a filtered copy of the warning.
enum class SaveWarning : uint8_t { none, disguised, save_submitted };

// How the story-save banner is drawn. This never enables or disables save protection.
enum class SaveWarningMode : std::uint8_t {
    Temporary = 0, // Default. Show the banner briefly after a model swap, then hide it.
    Always = 1,    // Classic always-visible banner while protection is active.
    Off = 2,       // Never draw the banner. Protection stays active.
};

// Wall-clock time the Temporary banner stays up after a model swap activates protection.
inline constexpr double kSaveWarningTemporarySeconds = 8.0;

// draw_toast fades across the last 0.45s of the lifetime it is given.
inline constexpr double kSaveWarningFadeSeconds = 0.45;

class SaveProtection {
public:
    void observe(bool disguised, std::optional<uint64_t> writes) noexcept {
        if (!disguised) {
            save_submitted_ = false;
        } else if (writes && last_writes_ && *writes != *last_writes_) {
            save_submitted_ = true;
        }
        disguised_ = disguised;
        last_writes_ = writes;
    }

    [[nodiscard]] bool disguised() const noexcept { return disguised_; }

    [[nodiscard]] SaveWarning warning() const noexcept {
        if (!disguised_) {
            return SaveWarning::none;
        }
        return save_submitted_ ? SaveWarning::save_submitted : SaveWarning::disguised;
    }

private:
    bool disguised_ = false;
    bool save_submitted_ = false;
    std::optional<uint64_t> last_writes_;
};

[[nodiscard]] inline SaveWarningMode sanitize_save_warning_mode(int raw) noexcept {
    switch (raw) {
        case static_cast<int>(SaveWarningMode::Always):
            return SaveWarningMode::Always;
        case static_cast<int>(SaveWarningMode::Off):
            return SaveWarningMode::Off;
        case static_cast<int>(SaveWarningMode::Temporary):
        default:
            return SaveWarningMode::Temporary;
    }
}

[[nodiscard]] inline const char* save_warning_mode_label(SaveWarningMode mode) noexcept {
    switch (sanitize_save_warning_mode(static_cast<int>(mode))) {
        case SaveWarningMode::Always:
            return "Always";
        case SaveWarningMode::Off:
            return "Off";
        case SaveWarningMode::Temporary:
        default:
            return "Temporary";
    }
}

[[nodiscard]] inline int save_warning_mode_index(SaveWarningMode mode) noexcept {
    return static_cast<int>(sanitize_save_warning_mode(static_cast<int>(mode)));
}

[[nodiscard]] inline std::string_view trim_save_warning_mode_text(std::string_view text) noexcept {
    while (!text.empty()) {
        const unsigned char c = static_cast<unsigned char>(text.front());
        if (c != ' ' && c != '\t' && c != '\r' && c != '\n') {
            break;
        }
        text.remove_prefix(1);
    }
    while (!text.empty()) {
        const unsigned char c = static_cast<unsigned char>(text.back());
        if (c != ' ' && c != '\t' && c != '\r' && c != '\n') {
            break;
        }
        text.remove_suffix(1);
    }
    return text;
}

[[nodiscard]] inline bool save_warning_mode_text_eq(std::string_view a, std::string_view b) noexcept {
    if (a.size() != b.size()) {
        return false;
    }
    for (std::size_t i = 0; i < a.size(); ++i) {
        const auto ca = static_cast<unsigned char>(a[i]);
        const auto cb = static_cast<unsigned char>(b[i]);
        const unsigned char la = (ca >= 'A' && ca <= 'Z') ? static_cast<unsigned char>(ca + 32u) : ca;
        const unsigned char lb = (cb >= 'A' && cb <= 'Z') ? static_cast<unsigned char>(cb + 32u) : cb;
        if (la != lb) {
            return false;
        }
    }
    return true;
}

// Unknown text falls back to Temporary, the safe default. Protection is unaffected.
[[nodiscard]] inline SaveWarningMode save_warning_mode_from_text(std::string_view text) noexcept {
    const std::string_view trimmed = trim_save_warning_mode_text(text);
    if (save_warning_mode_text_eq(trimmed, "always")) {
        return SaveWarningMode::Always;
    }
    if (save_warning_mode_text_eq(trimmed, "off")) {
        return SaveWarningMode::Off;
    }
    return SaveWarningMode::Temporary;
}

// True when Freecam / Photo Mode has hidden the game HUD for a clean screenshot.
[[nodiscard]] inline bool freecam_photo_hud_hides_save_warning(bool freecam_active,
                                                               bool hide_hud,
                                                               bool photo_hud_hidden) noexcept {
    return photo_hud_hidden || (freecam_active && hide_hud);
}

// What the overlay should draw. `warning == none` means draw nothing.
struct SaveWarningBannerView {
    SaveWarning warning = SaveWarning::none;
    double opacity_sec = 0.0; // Toast lifetime. Above kSaveWarningFadeSeconds stays solid.
};

// Presentation filter only. `protection_warning` is not modified.
[[nodiscard]] inline SaveWarningBannerView resolve_save_warning_banner(
    SaveWarning protection_warning,
    SaveWarningMode mode,
    double remaining_sec,
    bool freecam_hud_hidden) noexcept {
    SaveWarningBannerView view{};
    if (protection_warning == SaveWarning::none || freecam_hud_hidden) {
        return view;
    }
    const SaveWarningMode clean = sanitize_save_warning_mode(static_cast<int>(mode));
    if (clean == SaveWarningMode::Off) {
        return view;
    }
    if (clean == SaveWarningMode::Always) {
        view.warning = protection_warning;
        view.opacity_sec = 1.0;
        return view;
    }
    if (std::isfinite(remaining_sec) && remaining_sec > 0.0) {
        view.warning = protection_warning;
        view.opacity_sec = remaining_sec;
    }
    return view;
}

// Counts the Temporary banner. It does not own or clear SaveProtection.
class SaveWarningBannerClock {
public:
    // A new NPC model swap committed. The next advance() while protection is
    // active restarts the Temporary window, including a re-swap that never
    // passed through "not disguised".
    void note_model_swap() noexcept { ++swap_serial_; }

    // Original protagonist restored. The next swap starts a fresh window.
    void note_restore() noexcept {
        episode_active_ = false;
        remaining_sec_ = 0.0;
        seen_serial_ = swap_serial_;
    }

    void advance(SaveWarning protection_warning, double dt_sec) noexcept {
        if (protection_warning == SaveWarning::none) {
            episode_active_ = false;
            remaining_sec_ = 0.0;
            seen_serial_ = swap_serial_;
            return;
        }
        const bool fresh = !episode_active_ || seen_serial_ != swap_serial_;
        if (fresh) {
            remaining_sec_ = kSaveWarningTemporarySeconds;
            episode_active_ = true;
            seen_serial_ = swap_serial_;
        }
        double dt = 0.0;
        if (std::isfinite(dt_sec) && dt_sec > 0.0) {
            dt = dt_sec > 120.0 ? 120.0 : dt_sec;
        }
        if (dt > 0.0) {
            remaining_sec_ = remaining_sec_ > dt ? (remaining_sec_ - dt) : 0.0;
        }
    }

    [[nodiscard]] double remaining_sec() const noexcept { return remaining_sec_; }
    [[nodiscard]] bool episode_active() const noexcept { return episode_active_; }

private:
    bool episode_active_ = false;
    double remaining_sec_ = 0.0;
    std::uint64_t swap_serial_ = 0;
    std::uint64_t seen_serial_ = 0;
};

} // namespace vise_menu
