#pragma once

#include "dev_action_queue.hpp"
#include "hover_preview_target.hpp"
#include "save_protection.hpp"
#include "preview.hpp"

#include "menu_i18n.hpp"
#include "row_key_bindings.hpp"
#include "sdl3_gamepad.hpp"

#include <algorithm>
#include <array>
#include <atomic>
#include <cmath>
#include <cstdint>
#include <functional>
#include <mutex>
#include <optional>
#include <string>
#include <string_view>
#include <unordered_map>
#include <utility>
#include <vector>

struct ImDrawList;
struct ImFont;

namespace vise_menu {

enum class ThemeId : int {
    ClassicBlue = 0, // Iconic VMenuBase royal blue banner + crisp white highlight
    ViceDusk    = 1, // Leonida sunset indigo-to-magenta gradient + cyan accent
    Crimson     = 2, // Deep red banner
    Emerald     = 3, // Franklin green-inspired banner
    Midnight    = 4, // Matte charcoal + gold accent
    Count       = 5,
};

enum class MenuSoundEvent {
    Open,
    Close,
    Navigate,
    Select,
    Back,
    ToggleOn,
    ToggleOff,
    SliderStep,
    Favorite,
};

inline constexpr float kUiScaleMin = 0.85f;
inline constexpr float kUiScaleMax = 1.50f;
inline constexpr std::array<float, 5> kUiScalePresets = {
    0.85f, 1.00f, 1.15f, 1.30f, 1.50f,
};

// Menu text size on top of ui_scale. Capped at 1.30x so body text still fits the row height.
inline constexpr float kFontScaleMin = 0.85f;
inline constexpr float kFontScaleMax = 1.30f;
inline constexpr std::array<float, 4> kFontScalePresets = {
    0.85f, 1.00f, 1.15f, 1.30f,
};

inline constexpr float kMenuOpacityMin = 0.80f;
inline constexpr float kMenuOpacityMax = 1.00f;
inline constexpr float kMenuOpacityDefault = 0.95f;
inline constexpr std::array<float, 4> kMenuOpacityPresets = {
    0.80f, 0.90f, 0.95f, 1.00f,
};

[[nodiscard]] inline float sanitize_ui_scale(float v) noexcept {
    if (!std::isfinite(v)) {
        return 1.0f;
    }
    return std::clamp(v, kUiScaleMin, kUiScaleMax);
}

[[nodiscard]] inline float sanitize_font_scale(float v) noexcept {
    if (!std::isfinite(v)) {
        return 1.0f;
    }
    return std::clamp(v, kFontScaleMin, kFontScaleMax);
}

[[nodiscard]] inline int font_scale_to_preset_index(float v) noexcept {
    const float clamped = sanitize_font_scale(v);
    int best_idx = 1; // 1.00x
    float best_diff = 999.0f;
    for (std::size_t i = 0u; i < kFontScalePresets.size(); ++i) {
        const float diff = std::fabs(clamped - kFontScalePresets[i]);
        if (diff < best_diff) {
            best_diff = diff;
            best_idx = static_cast<int>(i);
        }
    }
    return best_idx;
}

[[nodiscard]] inline int ui_scale_to_preset_index(float v) noexcept {
    const float clamped = sanitize_ui_scale(v);
    int best_idx = 1; // 1.00x
    float best_diff = 999.0f;
    for (std::size_t i = 0u; i < kUiScalePresets.size(); ++i) {
        const float diff = std::fabs(clamped - kUiScalePresets[i]);
        if (diff < best_diff) {
            best_diff = diff;
            best_idx = static_cast<int>(i);
        }
    }
    return best_idx;
}

[[nodiscard]] inline float sanitize_menu_opacity(float v) noexcept {
    if (!std::isfinite(v)) {
        return kMenuOpacityDefault;
    }
    return std::clamp(v, kMenuOpacityMin, kMenuOpacityMax);
}

[[nodiscard]] inline int menu_opacity_to_preset_index(float v) noexcept {
    const float clamped = sanitize_menu_opacity(v);
    int best_idx = 2; // 95%
    float best_diff = 999.0f;
    for (std::size_t i = 0u; i < kMenuOpacityPresets.size(); ++i) {
        const float diff = std::fabs(clamped - kMenuOpacityPresets[i]);
        if (diff < best_diff) {
            best_diff = diff;
            best_idx = static_cast<int>(i);
        }
    }
    return best_idx;
}

[[nodiscard]] inline const char* cardinal_from_heading_deg(float heading_deg) noexcept {
    if (!std::isfinite(heading_deg)) {
        return "N";
    }
    float deg = std::fmod(heading_deg, 360.0f);
    if (deg < 0.0f) {
        deg += 360.0f;
    }
    if (deg >= 360.0f) {
        deg = 0.0f;
    }
    constexpr std::array<const char*, 8> kCardinals = {
        "N", "NE", "E", "SE", "S", "SW", "W", "NW",
    };
    const int idx = static_cast<int>(std::floor((deg + 22.5f) / 45.0f)) & 7;
    return kCardinals[static_cast<std::size_t>(idx)];
}

struct MenuSettings {
    int theme = static_cast<int>(ThemeId::ClassicBlue);
    float pos_x = 0.024f;
    float pos_y = 0.036f;
    float width = 0.225f; // Classic VMenuBase 22.5% screen width
    float ui_scale = 1.0f; // Global UI & HUD scale multiplier (0.85x..1.50x)
    float font_scale = 1.0f; // Menu text size multiplier on top of ui_scale (0.85x..1.30x)
    float menu_opacity = kMenuOpacityDefault; // Panel background opacity (0.80..1.00, default 0.95)
    int toggle_vk = 0x2D; // VK_INSERT (fresh default; avoids F4 conflict with Kerosene)
    bool picture_previews = true;
    bool show_telemetry_hud = false; // Compact corner Telemetry HUD bar (default OFF)
    bool show_perf_hud = false;      // Compact corner FPS + Tick-ms profiler readout (default OFF)
    bool lock_game_input = true;
    bool gamepad_enabled = true;     // Dynamic XInput & SDL3 PlayStation/Xbox gamepad navigation
    int gamepad_combo = 0;           // 0 = RB/R1 + D-Pad Left, 1 = RB/R1 + A/Cross, 2 = LB/L1 + D-Pad Left, 3 = LB/L1 + D-Pad Right
    bool sound_haptics = true;       // Subtle UI sound cues + gamepad haptics
    bool live_hover_previews = true;
    // Adds a "Quit Game" row (with a confirm press) to the game's pause menu. Off by
    // default so it never doubles up with another mod that already adds one.
    bool pause_quit_row = false;
    // ReVISE: the windows scripts open together with the menu (vise.ui.window in vise.ui.on_menu). Off by default:
    // they open behind the menu, and most of these scripts have a page of their own in it.
    bool script_windows = false;
    // ReVISE: "Remove Trackers on Spawn", on by default and kept. Only for vehicles the menu spawns.
    bool spawn_without_tracker = true;
    // Opt-in local Windows Named Pipe (\\.\pipe\VISE-Menu-Control) for Stream Deck / macro pads.
    // Strictly disabled by default; local current-user DACL only, zero network/TCP sockets.
    bool control_pipe_enabled = false;
    // Story-save banner only. Does not turn save protection on or off.
    SaveWarningMode save_warning_mode = SaveWarningMode::Temporary;
    std::string language = "en";     // UI locale code ("en", "zh-CN", or plugins/locales/<lang>.json)
};

// Optional fallback glyph atlas supplied by render backends (e.g. DX12 GDI YaHei
// atlas) for UTF-8 / CJK codepoints not present in the active ImFont atlas.
struct FallbackGlyphMetrics {
    bool valid = false;
    float advance_x = 0.0f;
    float x0 = 0.0f;
    float y0 = 0.0f;
    float x1 = 0.0f;
    float y1 = 0.0f;
    float u0 = 0.0f;
    float v0 = 0.0f;
    float u1 = 0.0f;
    float v1 = 0.0f;
};

struct FallbackGlyphProvider {
    void* ctx = nullptr;
    float reference_size_px = 24.0f;
    std::uint64_t texture_id = 0u;
    bool (*lookup_glyph)(void* ctx, std::uint32_t codepoint, FallbackGlyphMetrics& out) noexcept = nullptr;
};

enum class RowKind {
    Action,
    Submenu,
    Toggle,
    IntSlider,
    FloatSlider,
    Choice,
    SectionHeader,
    SearchTrigger,
    TextInput,
};

struct MenuRow {
    art::Picture picture{};
    RowKind kind = RowKind::Action;
    // Stable, untranslated row id ("<page id>/<slug>"). Builders may leave it
    // empty: MenuUi derives it from the English label before translating (see
    // row_key_bindings.hpp). Set it explicitly when a label changes with state.
    std::string id;
    // Optional target row id for management rows (e.g. Settings -> Key Bindings)
    // so pressing Ctrl+K rebinds the underlying row while keeping `id` unique on the page.
    std::string bind_target_row_id;
    std::string bind_target_label;
    std::string label;
    std::string description;
    std::string target_menu;
    std::string right_text;
    bool starred = false;
    HoverPreviewTarget hover_preview{};

    bool bool_val = false;
    int int_val = 0;
    int int_min = 0;
    int int_max = 100;
    int int_step = 1;

    float float_val = 0.0f;
    float float_min = 0.0f;
    float float_max = 1.0f;
    float float_step = 0.1f;
    std::string float_fmt = "%.1f";

    std::vector<std::string> choices;
    int choice_index = 0;

    std::string input_prompt;
    std::string input_initial;

    std::function<void()> on_activate;
    std::function<void()> on_secondary;
    std::function<void(bool)> on_toggle;
    std::function<void(int)> on_int;
    std::function<void(float)> on_float;
    std::function<void(int)> on_choice;
    std::function<void(const std::string&)> on_text_submit;
    std::string search_aliases;
};

struct MenuPage {
    std::string id;
    std::string subtitle;
    std::vector<MenuRow> rows;
    // Compatibility aliases from removed legacy row_ids on this page to their new
    // canonical row_ids (e.g. same-category vehicle variants moved into model submenus).
    std::vector<std::pair<std::string, std::string>> legacy_row_aliases;
    bool searchable = false;
    // False on pages addressed by a position in a list that changes (the page
    // for spawned object #N, nearby NPC #N): a key bound there would later act
    // on whatever entity is at that position, so their rows cannot be bound.
    bool bindable = true;
    bool show_preview_status = false;
};

// Translate a fresh snapshot, never the trainer state or callback arguments.
// This is also the audit boundary for composed labels and search aliases.
void localize_menu_page(MenuPage& page, const MenuI18n& i18n);

// Gives every row of a freshly built (still English) page its stable id.
inline void assign_menu_row_ids(MenuPage& page, std::string_view page_id) {
    assign_row_ids(page_id, page.rows, [](const MenuRow& r) { return r.kind == RowKind::SectionHeader; });
}

// Rows a key can run: the same thing Enter does on them. Rows that open
// something (a submenu, a text prompt, the search bar) are not bindable.
[[nodiscard]] inline bool is_row_kind_bindable(RowKind kind) noexcept {
    switch (kind) {
        case RowKind::Action:
        case RowKind::Toggle:
        case RowKind::IntSlider:
        case RowKind::FloatSlider:
        case RowKind::Choice:
            return true;
        case RowKind::Submenu:
        case RowKind::SectionHeader:
        case RowKind::SearchTrigger:
        case RowKind::TextInput:
        default:
            return false;
    }
}

struct RowRunOutcome {
    enum class Status : std::uint8_t {
        Ran,         // The row's callback ran (or the row had none).
        NotFound,    // No row with that id on its page right now.
        NotBindable, // The row exists but opens something; see is_row_kind_bindable().
        NoBuilder,   // No page builder installed.
    };
    Status status = Status::NotFound;
    RowKind kind = RowKind::Action;
    std::string label;        // English label of the row.
    bool toggle_state = false; // New state, for toggle rows.
    std::string choice_label; // New option, for choice rows that cycle.
};

struct KeyCaptureResult {
    KeyCaptureEvent event = KeyCaptureEvent::None;
    std::string row_id;
    std::string label; // English label of the row being bound.
    KeyChord chord{};
};

enum class ScriptTickStatus { Live, Waiting, Stalled };

struct HudState {
    ScriptTickStatus script_tick_status = ScriptTickStatus::Live;
    SaveWarning save_warning = SaveWarning::none;
    // Toast lifetime for the banner. 0 hides it. Above the fade window stays solid.
    double save_warning_opacity_sec = 0.0;
    bool show_speedometer = false;
    bool use_mph = false;
    bool in_vehicle = false;
    float speed_kmh = 0.0f;
    float engine_rpm = -1.0f; // >= 0.0f when valid (GET_VEHICLE_ENVEFF_SCALE avg engine RPM, -1.0f invalid)
    float player_x = 0.0f;
    float player_y = 0.0f;
    float player_z = 0.0f;
    float heading_deg = 0.0f;
    int clock_hour = 12;
    int clock_min = 0;
    int wanted_level = 0;
    bool noclip_active = false;
    bool freecam_active = false;
    bool natives_ready = false;
    float fps = 0.0f;
    float tick_last_ms = 0.0f;
    float tick_avg_ms = 0.0f;
    float tick_max_ms = 0.0f;
    float tick_hz = 0.0f;
    std::string protagonist_name; // "Jason" / "Lucia" when known, empty otherwise
    std::string zone_name;        // Live Leonida region / area name (e.g. "Vice City", "Leonida Keys")
    uint32_t street_hash = 0u;    // Live PATH::GET_STREET_NAME_AT_COORD JOAAT32 hash
    bool on_road = false;         // Live PATH::IS_POINT_ON_ROAD readout
    std::string animal_hint;      // Empty unless animal controls are engaged
};

struct MenuPanelBounds {
    float x = 0.0f;
    float y = 0.0f;
    float width = 0.0f;
    float height = 0.0f;
};

// Panel geometry and base text sizes of the main menu column, shared by the
// renderer and menu_panel_bounds() so both always agree.
//
// Every size is tuned for a surface 1080 pixels tall. On a taller surface
// (1440p, 4K) the whole panel grows with the surface height, so the menu keeps
// the same share of the screen. `scale` is that growth times the user's
// ui_scale: multiply any fixed pixel size of the panel by it. `text_scale` is
// `scale` times the user's font_scale: multiply text sizes, and controls that
// hold text, by it.
struct MenuLayout {
    float scale = 1.0f;
    float text_scale = 1.0f;
    float menu_x = 0.0f;
    float menu_y = 0.0f;
    float menu_w = 0.0f;
    float pad_x = 0.0f;
    float header_h = 0.0f;
    float sub_h = 0.0f;
    float filter_h = 0.0f;
    float row_h = 0.0f;
    float footer_h = 0.0f;
    float body_ref = 0.0f;  // Row text size at scale 1.0; text sizes derive from it.
    float body_size = 0.0f; // body_ref * text_scale.
};

inline constexpr float kMenuFontPx = 17.0f;
inline constexpr float kMaxMenuFontDensity = 4.0f;
// Thousands of CJK glyphs: full density would need an 80 MB texture instead of 32 MB.
inline constexpr float kMaxCjkFontDensity = 2.5f;

// Glyph raster scale that matches the size the menu paints its rows at, so text is
// not a 17px atlas stretched up on high-resolution screens.
[[nodiscard]] float menu_font_density(const MenuSettings& settings, float screen_w, float screen_h,
                                      bool full_cjk) noexcept;

[[nodiscard]] MenuLayout compute_menu_layout(const MenuSettings& settings, float screen_w, float screen_h,
                                             bool show_filter) noexcept;

// Pure VMenuBase-inspired menu state & ImDrawList canvas renderer.
// Zero standard ImGui windows or widgets — every pixel is drawn directly onto
// the transparent overlay draw list.
class MenuUi {
public:
    MenuUi();

    void set_settings(const MenuSettings& s) {
        const MenuSettings defaults{};
        MenuSettings clean = s;
        clean.theme = std::clamp(clean.theme, 0, static_cast<int>(ThemeId::Count) - 1);
        clean.width = std::isfinite(clean.width) ? std::clamp(clean.width, 0.18f, 0.30f) : defaults.width;
        clean.pos_x = std::isfinite(clean.pos_x) ? std::clamp(clean.pos_x, 0.01f, 0.75f) : defaults.pos_x;
        clean.pos_y = std::isfinite(clean.pos_y) ? std::clamp(clean.pos_y, 0.01f, 0.40f) : defaults.pos_y;
        clean.ui_scale = sanitize_ui_scale(clean.ui_scale);
        clean.font_scale = sanitize_font_scale(clean.font_scale);
        clean.menu_opacity = sanitize_menu_opacity(clean.menu_opacity);
        clean.language = sanitize_language_code(clean.language);
        if (clean.language != settings_.language) {
            (void)global_menu_i18n().set_language(clean.language);
            page_dirty_.store(true, std::memory_order_release);
        }
        if (std::fabs(clean.ui_scale - settings_.ui_scale) > 0.001f ||
            std::fabs(clean.width - settings_.width) > 0.0005f ||
            std::fabs(clean.pos_x - settings_.pos_x) > 0.0005f ||
            std::fabs(clean.pos_y - settings_.pos_y) > 0.0005f) {
            last_menu_bounds_ = {};
            last_bounds_screen_w_ = 0.0f;
            last_bounds_screen_h_ = 0.0f;
        }
        settings_ = clean;
    }
    [[nodiscard]] MenuSettings settings() const { return settings_; }

    void set_open(bool open) noexcept;
    [[nodiscard]] bool is_open() const noexcept { return open_; }
    void toggle_open() noexcept { if (!key_capture_active_) set_open(!open_); }
    // Event callbacks may run on the script thread. Only the overlay mutates the UI.
    void request_open() noexcept { open_requested_.store(true, std::memory_order_relaxed); }
    void apply_open_request(bool foreground) noexcept {
        if (open_requested_.load(std::memory_order_relaxed) &&
            open_requested_.exchange(false, std::memory_order_relaxed) &&
            foreground && !key_capture_active_) {
            set_open(true);
        }
    }
    // Enqueues a remote/DevBridge action from any thread (Issue #219).
    vise::menu::DevActionEnqueueResult enqueue_dev_action(std::string_view kind_name,
                                              std::string_view key = {}) noexcept {
        return dev_actions_.enqueue_named(kind_name, key);
    }
    // Drains queued remote/DevBridge actions on the overlay thread before
    // publishing input-capture state. Drops queued actions when not foreground
    // or while capturing a row key binding.
    std::size_t apply_dev_actions(bool foreground) {
        if (!foreground || key_capture_active_) {
            dev_actions_.clear();
            return 0u;
        }
        return dev_actions_.drain([this](const vise::menu::DevAction& action) {
            switch (action.kind) {
            case vise::menu::DevActionKind::Open:
                set_open(true);
                break;
            case vise::menu::DevActionKind::Close:
                set_open(false);
                break;
            case vise::menu::DevActionKind::Toggle:
                toggle_open();
                break;
            case vise::menu::DevActionKind::Up:
                if (open_) nav_up();
                break;
            case vise::menu::DevActionKind::Down:
                if (open_) nav_down();
                break;
            case vise::menu::DevActionKind::Left:
                if (open_) nav_left();
                break;
            case vise::menu::DevActionKind::Right:
                if (open_) nav_right();
                break;
            case vise::menu::DevActionKind::Select:
                if (open_) nav_select();
                break;
            case vise::menu::DevActionKind::Back:
                if (open_) nav_back();
                break;
            case vise::menu::DevActionKind::RunAction:
                (void)run_row_by_id(action.key_view());
                break;
            case vise::menu::DevActionKind::None:
            default:
                break;
            }
        });
    }
    [[nodiscard]] bool has_visible_content(const HudState& hud) const noexcept;
    [[nodiscard]] MenuPanelBounds menu_panel_bounds(float screen_w, float screen_h) const noexcept;

    void push_toast(std::string message, double duration_sec = 2.6);
    void set_feedback_callback(std::function<void(MenuSoundEvent)> cb);
    void set_fallback_glyph_provider(FallbackGlyphProvider provider) noexcept { fallback_glyphs_ = provider; }

    // Active gamepad telemetry for dynamic PlayStation / Xbox footer hints & diagnostics.
    void set_active_gamepad(GamepadKind kind,
                            GamepadBackend backend = GamepadBackend::None,
                            std::string device_name = {});
    void set_active_gamepad_kind(GamepadKind kind) noexcept {
        active_gamepad_kind_.store(static_cast<std::uint8_t>(kind), std::memory_order_release);
    }
    [[nodiscard]] GamepadKind active_gamepad_kind() const noexcept {
        return static_cast<GamepadKind>(active_gamepad_kind_.load(std::memory_order_acquire));
    }
    [[nodiscard]] GamepadBackend active_gamepad_backend() const noexcept {
        return static_cast<GamepadBackend>(active_gamepad_backend_.load(std::memory_order_acquire));
    }
    [[nodiscard]] std::string active_gamepad_name() const;
    // Overrides the footer's toggle-binding suffix when an external host (PengVIn) owns the
    // keyboard and controller menu toggle hotkeys. Empty string hides the toggle suffix.
    void set_external_toggle_hint(std::string hint);
    [[nodiscard]] std::string footer_back_hint() const;
    [[nodiscard]] std::string footer_nav_hint(bool show_fast_scroll_hint = false) const;

    // Navigation input actions (driven by Keyboard, Xbox XInput, or SDL3 DualSense/DualShock).
    void nav_up();
    void nav_down();
    void nav_page_up();
    void nav_page_down();
    void nav_home();
    void nav_end();
    void nav_left();
    void nav_right();
    void nav_select();
    void nav_back();
    void nav_secondary();
    void mark_page_dirty() noexcept { page_dirty_.store(true, std::memory_order_release); }

    // Interactive catalog search / filter controls (activated via '/' or Ctrl+F or SearchTrigger row).
    void begin_filter();
    void end_filter(bool clear_query = false);
    void set_filter_text(std::string text);
    void filter_push_char(char ch);
    // One or more complete UTF-8 code points (Cyrillic, accented Latin, emoji).
    // ASCII controls below 0x20 and DEL (0x7F) are dropped. A partial sequence is not kept.
    void filter_push_utf8(std::string_view bytes);
    void filter_backspace();
    void clear_filter();
    [[nodiscard]] bool is_filter_active() const noexcept { return filter_active_ || text_input_active_; }
    [[nodiscard]] bool is_page_searchable() const noexcept;
    [[nodiscard]] const std::string& filter_text() const noexcept { return filter_text_; }
    [[nodiscard]] int filtered_row_count() const noexcept { return static_cast<int>(filtered_indices_.size()); }
    [[nodiscard]] const MenuRow* selected_row() const noexcept;
    [[nodiscard]] HoverPreviewSelection hover_preview_selection() const noexcept;

    // Interactive text-entry prompt (activated via RowKind::TextInput; shares keyboard capture
    // & game input suppression with filter mode via is_filter_active()/filter_push_char()).
    void begin_text_input(std::string prompt,
                          std::string initial_text,
                          std::function<void(const std::string&)> on_submit);
    void submit_text_input();
    void cancel_text_input();
    void text_input_push_char(char ch);
    void text_input_backspace();
    [[nodiscard]] bool is_text_input_active() const noexcept { return text_input_active_; }
    [[nodiscard]] const std::string& text_input_text() const noexcept { return text_input_text_; }
    [[nodiscard]] const std::string& text_input_prompt() const noexcept { return text_input_prompt_; }

    // Row key bindings (issue #219). Ctrl+K on a highlighted action/toggle row
    // starts "press a key to bind"; the capture rides on the text prompt, so the
    // overlays already route keys to it and keep them from the game. Call
    // poll_row_binding_keys() once per frame on the overlay thread. The prompt
    // stays up (draining) after the bound key, Esc or Delete until every key is
    // released, so the held key never reaches menu navigation; the search/Esc
    // paths of the overlays (clear_filter, end_filter) leave a capture alone.
    bool begin_key_capture();
    [[nodiscard]] bool is_key_capture_active() const noexcept { return key_capture_active_; }
    [[nodiscard]] KeyCaptureResult poll_row_binding_keys(const std::function<bool(int vk)>& key_down);

    // Secondary (F7, X / Square) on a toggle row without a secondary action of
    // its own hands that row to `handler`, which pins or unpins it as a startup toggle.
    // A row for which `is_pinned` is true shows a dot next to ON / OFF.
    void set_startup_pin_handler(std::function<void(const StartupToggle&)> handler,
                                 std::function<bool(std::string_view)> is_pinned = {}) {
        startup_pin_handler_ = std::move(handler);
        startup_is_pinned_ = std::move(is_pinned);
    }
    // Explains Secondary on the highlighted row, translated. Empty when it cannot be pinned.
    [[nodiscard]] std::string startup_pin_hint() const;

    // Builds the row's page fresh (English, ids assigned) and returns that row
    // (resolving legacy_row_aliases when needed).
    // OVERLAY THREAD ONLY (same as run_row_by_id).
    [[nodiscard]] std::optional<MenuRow> find_row_by_id(std::string_view row_id,
                                                        bool* out_page_bindable = nullptr);
    // Builds a single untranslated page snapshot with stable row ids assigned.
    // Returns std::nullopt when no builder is installed or `page_id` falls back
    // to another page (e.g. unknown page falling back to "main").
    // OVERLAY THREAD ONLY.
    [[nodiscard]] std::optional<MenuPage> build_page_snapshot(std::string_view page_id) const;
    // Runs a row by id exactly like Enter would, without opening the menu.
    // OVERLAY THREAD ONLY: it calls the page builder and touches MenuUi state
    // (page_builder_, action_observer_, page_dirty_ consumers) without a lock,
    // just as a menu press does. A caller on another thread (a pipe, a
    // menu-ext call from another plugin) must queue the row id and let the
    // overlay thread call this, never call it directly.
    RowRunOutcome run_row_by_id(std::string_view row_id);
    // Flips or idempotently sets a Toggle row by stable row_id without opening the menu.
    // Returns NotBindable if the row exists but is not a bindable Toggle.
    // OVERLAY THREAD ONLY.
    RowRunOutcome set_toggle_row_by_id(std::string_view row_id,
                                       std::optional<bool> desired_state = std::nullopt,
                                       bool* out_changed = nullptr);

    // Rebuilds the current page rows from the trainer builder before drawing.
    void set_action_observer(std::function<void()> observer) { action_observer_ = std::move(observer); }
    [[nodiscard]] const char* script_status_banner(ScriptTickStatus status) const noexcept;
    void set_page_builder(std::function<MenuPage(const std::string& menu_id)> builder);
    void reset_to_root();

    // Renders the menu + toast + optional speedometer + optional telemetry HUD onto ImDrawList.
    void render(ImDrawList* dl, float screen_w, float screen_h,
                ImFont* title_font, ImFont* body_font, ImFont* bold_font,
                const HudState& hud, float dt_sec, const art::DrawPicture& draw_picture = {});

    [[nodiscard]] const std::string& current_menu_id() const noexcept { return current_menu_id_; }
    [[nodiscard]] int selected_index() const noexcept { return selected_index_; }
    [[nodiscard]] std::string breadcrumb_text() const;
    [[nodiscard]] float current_fps() const noexcept { return smoothed_fps_; }

private:
    void ensure_page_loaded(bool force = true);
    void rebuild_filtered_indices();
    [[nodiscard]] bool is_selectable(int index) const noexcept;
    [[nodiscard]] bool can_pin_row(const MenuRow& row) const;
    void clamp_selection();
    void enter_submenu(const std::string& target_id);
    void step_row_horizontal(int delta);
    void emit_feedback(MenuSoundEvent ev) noexcept;
    [[nodiscard]] std::optional<MenuRow> find_row_by_id_impl(std::string_view row_id, bool* page_bindable);

    MenuSettings settings_{};
    bool open_ = false;
    std::atomic<bool> open_requested_{false};
    vise::menu::MenuDevActionQueue dev_actions_{};
    std::string current_menu_id_ = "main";
    std::vector<std::string> nav_stack_;
    std::vector<std::string> nav_titles_;
    std::unordered_map<std::string, int> last_selected_;
    int selected_index_ = 0;
    uint64_t hover_page_revision_ = 0u;
    int scroll_offset_ = 0;
    float smooth_sel_y_ = -1.0f;
    float smooth_scroll_frac_ = -1.0f;
    float smoothed_fps_ = 0.0f;

    bool filter_active_ = false;
    std::string filter_text_;
    std::vector<int> filtered_indices_;
    std::vector<int> selectable_ordinals_;
    int selectable_total_ = 0;
    float filter_blink_sec_ = 0.0f;

    bool text_input_active_ = false;
    std::string text_input_prompt_;
    std::string text_input_text_;
    std::function<void(const std::string&)> text_input_submit_;

    bool key_capture_active_ = false;
    bool capture_trigger_was_down_ = false;
    std::function<void(const StartupToggle&)> startup_pin_handler_;
    std::function<bool(std::string_view)> startup_is_pinned_;
    std::string key_capture_row_id_;
    std::string key_capture_label_;   // English
    std::string key_capture_display_; // As shown (translated)
    KeyCaptureMachine key_capture_{};

    std::function<MenuPage(const std::string&)> page_builder_;
    std::function<void(MenuSoundEvent)> feedback_cb_;
    MenuPage active_page_{};
    bool page_loaded_ = false;
    std::atomic<bool> page_dirty_{true};
    float page_refresh_accum_sec_ = 0.0f;

    template <class Callback, class... Args>
    void invoke_row_callback(const Callback& callback, Args&&... args) {
        if (callback) {
            try {
                if (action_observer_) action_observer_();
                callback(std::forward<Args>(args)...);
            } catch (...) {}
        }
    }

    std::function<void()> action_observer_;
    FallbackGlyphProvider fallback_glyphs_{};
    std::uint64_t loaded_i18n_rev_ = 0u;
    mutable std::string status_banner_cache_;
    std::string toast_text_;
    double toast_remaining_sec_ = 0.0;
    MenuPanelBounds last_menu_bounds_{};
    float last_bounds_screen_w_ = 0.0f;
    float last_bounds_screen_h_ = 0.0f;
    std::atomic<std::uint8_t> active_gamepad_kind_{static_cast<std::uint8_t>(GamepadKind::None)};
    std::atomic<std::uint8_t> active_gamepad_backend_{static_cast<std::uint8_t>(GamepadBackend::None)};
    mutable std::mutex gamepad_info_mutex_{};
    std::string active_gamepad_name_{};
    bool has_external_toggle_hint_ = false;
    std::string external_toggle_hint_{};
};

// vise.ini [vise] keys that decide whether the D3D11 menu HWND may appear
// before the player opens the menu. Missing keys keep the defaults.
struct MenuWindowIni {
    bool enable_overlay = true;
    bool menu_window_hidden = false;
};

[[nodiscard]] MenuWindowIni parse_menu_window_ini(std::string_view text) noexcept;

// True when an empty top-level popup must stay hidden until the menu opens:
// `menu_window = hidden`, or Wine/Proton with `enable_overlay = false`.
[[nodiscard]] bool overlay_popup_suppressed(bool running_under_wine, MenuWindowIni ini) noexcept;

// `any_content` includes the open menu, toasts, and optional HUD.
// The HWND stays hidden until the menu has actually been opened (graphics not
// ready yet), on the compact Wine/Proton path, and while the popup is suppressed.
[[nodiscard]] bool overlay_hwnd_should_show(bool menu_open,
                                           bool any_content,
                                           bool graphics_ready,
                                           bool hwnd_fallback,
                                           bool popup_suppressed) noexcept;

// Extended style bits always applied to the overlay HWND. Includes
// WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE. Never includes WS_VISIBLE.
[[nodiscard]] std::uint32_t overlay_window_ex_style(bool use_noredirection_bitmap) noexcept;

// Show command used at CreateWindow time. The window is not mapped until the
// menu is opened.
[[nodiscard]] int overlay_startup_show_command() noexcept;

} // namespace vise_menu
