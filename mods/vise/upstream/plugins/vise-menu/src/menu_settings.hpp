#pragma once

#include "input_nav.hpp"
#include "leonida_landmarks.hpp"
#include "menu_ui.hpp"
#include "row_key_bindings.hpp"

#include <algorithm>
#include <array>
#include <atomic>
#include <cctype>
#include <cmath>
#include <cstddef>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <filesystem>
#include <fstream>
#include <limits>
#include <optional>
#include <sstream>
#include <string>
#include <string_view>
#include <system_error>
#include <utility>
#include <vector>

#ifdef _WIN32
#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#ifndef NOMINMAX
#define NOMINMAX
#endif
#include <Windows.h>
#endif
#if !defined(_WIN32) || defined(PENGVIN_NATIVE)
#include "vise_menu_platform.hpp"
#endif

namespace vise_menu {

inline constexpr std::size_t kMaxCustomBookmarks = 64u;
inline constexpr std::uintmax_t kMaxSettingsFileBytes = 512u * 1024u;
inline constexpr std::wstring_view kSettingsFileName = L"vise-menu-settings.json";

inline constexpr std::array<int, 6> kAllowedToggleKeyVks = {
    0x2D, // VK_INSERT
    0x73, // VK_F4
    0x74, // VK_F5
    0x77, // VK_F8
    0x78, // VK_F9
    0x24, // VK_HOME
};

// 1 = Kerosene.asi is beside this plugin (Insert only). 0 = it is not (Insert and F4).
// Starts at 1 so callers that have not probed yet keep Insert-only, matching shipped tests.
inline std::atomic<int> g_menu_kerosene_coexists{1};
inline std::atomic<bool> g_menu_kerosene_probed{false};

// True when `Kerosene.asi` is a regular file in the same directory as `module_file`.
[[nodiscard]] inline bool kerosene_asi_beside_module(const std::filesystem::path& module_file) noexcept {
    try {
        if (module_file.empty()) {
            return false;
        }
        const auto dir = module_file.parent_path();
        if (dir.empty()) {
            return false;
        }
        std::error_code ec;
        const auto sibling = dir / L"Kerosene.asi";
        const auto st = std::filesystem::symlink_status(sibling, ec);
        if (ec || st.type() == std::filesystem::file_type::not_found) {
            return false;
        }
        if (std::filesystem::is_symlink(st)) {
            return false;
        }
        return std::filesystem::is_regular_file(st);
    } catch (...) {
        return false;
    }
}

[[nodiscard]] inline bool menu_kerosene_coexists() noexcept {
    if (!g_menu_kerosene_probed.load(std::memory_order_acquire)) {
        return true;
    }
    return g_menu_kerosene_coexists.load(std::memory_order_acquire) != 0;
}

// Defined after the module-path helpers. Declared here so toggle-key callers can see it.
inline void probe_menu_toggle_kerosene_asi() noexcept;

[[nodiscard]] inline bool module_filename_is_vise_menu_asi(std::wstring_view name) noexcept {
    constexpr std::wstring_view kPlugin{L"vise-menu.asi"};
    if (name.size() != kPlugin.size()) {
        return false;
    }
    for (std::size_t i = 0u; i < kPlugin.size(); ++i) {
        wchar_t c = name[i];
        if (c >= L'A' && c <= L'Z') {
            c = static_cast<wchar_t>(c - L'A' + L'a');
        }
        if (c != kPlugin[i]) {
            return false;
        }
    }
    return true;
}

// Keys that open and close the menu.
// Insert (0x2D) also accepts F4 when Kerosene.asi is not installed, so a TKL / 60%
// board can open the menu on first launch. When Kerosene.asi is present, Insert stays
// alone so F4 does not collide with Kerosene. An explicit F4 choice still keeps Insert.
[[nodiscard]] constexpr std::array<int, 2> menu_toggle_keys(int toggle_vk, bool kerosene_coexists) noexcept {
    const int vk = toggle_vk > 0 ? toggle_vk : 0x2D;
    if (vk == 0x2D) {
        return kerosene_coexists ? std::array<int, 2>{0x2D, 0x2D} : std::array<int, 2>{0x2D, 0x73};
    }
    return {vk, vk == 0x73 ? 0x2D : vk};
}

// One-argument form. Uses the init probe (Insert-only until vise-menu.asi learns
// that Kerosene.asi is absent).
[[nodiscard]] inline std::array<int, 2> menu_toggle_keys(int toggle_vk) noexcept {
    return menu_toggle_keys(toggle_vk, menu_kerosene_coexists());
}

// Home also jumps to the top of a list, unless it is the toggle key.
[[nodiscard]] constexpr bool menu_home_key_is_free(int toggle_vk) noexcept {
    return toggle_vk != 0x24;
}

[[nodiscard]] constexpr std::string_view menu_toggle_key_label(int toggle_vk, bool kerosene_coexists) noexcept {
    switch (toggle_vk) {
    case 0x73: return "F4 or Insert";
    case 0x74: return "F5";
    case 0x77: return "F8";
    case 0x78: return "F9";
    case 0x24: return "Home";
    case 0x2D:
    case 0:    return kerosene_coexists ? "Insert" : "Insert or F4";
    default:   return "Insert";
    }
}

[[nodiscard]] inline std::string_view menu_toggle_key_label(int toggle_vk) noexcept {
    return menu_toggle_key_label(toggle_vk, menu_kerosene_coexists());
}

struct QuickHotkeyChoice {
    int vk = 0;
    const char* label = "Off";
};

// Opt-in quick hotkey choices (default 0 = Off so zero collisions with Kerosene F5/F6/F7/F8/F11 or vise-mnk F2).
inline constexpr std::array<QuickHotkeyChoice, 19> kQuickHotkeyChoices = {{
    {0,    "Off"},
    {0x74, "F5"},
    {0x75, "F6"},
    {0x76, "F7"},
    {0x77, "F8"},
    {0x78, "F9"},
    {0x79, "F10"},
    {0x7A, "F11"},
    {0x7B, "F12"},
    {0x60, "Num 0"},
    {0x61, "Num 1"},
    {0x62, "Num 2"},
    {0x63, "Num 3"},
    {0x64, "Num 4"},
    {0x65, "Num 5"},
    {0x66, "Num 6"},
    {0x67, "Num 7"},
    {0x68, "Num 8"},
    {0x69, "Num 9"},
}};

[[nodiscard]] inline bool is_valid_quick_hotkey_vk(int vk) noexcept {
    for (const auto& c : kQuickHotkeyChoices) {
        if (c.vk == vk) {
            return true;
        }
    }
    return false;
}

[[nodiscard]] inline int sanitize_quick_hotkey_vk(int vk) noexcept {
    return is_valid_quick_hotkey_vk(vk) ? vk : 0;
}

[[nodiscard]] inline int quick_hotkey_vk_to_index(int vk) noexcept {
    for (std::size_t i = 0u; i < kQuickHotkeyChoices.size(); ++i) {
        if (kQuickHotkeyChoices[i].vk == vk) {
            return static_cast<int>(i);
        }
    }
    return 0;
}

[[nodiscard]] inline const char* quick_hotkey_vk_label(int vk) noexcept {
    for (const auto& c : kQuickHotkeyChoices) {
        if (c.vk == vk) {
            return c.label;
        }
    }
    return "Off";
}

struct CustomBookmark {
    std::string name;
    float x = 0.0f;
    float y = 0.0f;
    float z = 0.0f;
    float heading_rad = 0.0f;
};

inline constexpr float kNormalRunSpeed = 1.0f;

[[nodiscard]] inline float sanitize_fast_run_multiplier(float value) noexcept {
    return std::isfinite(value) && value > kNormalRunSpeed + 0.01f
        ? std::min(value, 3.0f)
        : kNormalRunSpeed;
}

[[nodiscard]] inline bool fast_run_needs_reset(float requested, bool reset_pending,
                                               bool override_active) noexcept {
    return override_active || (reset_pending && sanitize_fast_run_multiplier(requested) == kNormalRunSpeed);
}

struct TrainerPreferences {
    bool speedometer_enabled = false;
    bool speed_use_mph = false; // false = KM/H, true = MPH
    float fast_run_mult = 1.0f;
    bool super_jump = false;
    float boost_speed = 70.0f;
    int longarm_carry_limit = 2;
    float noclip_speed = 35.0f;
    float freecam_speed = 30.0f;
    bool save_toggles = true;
    bool save_protection = true;
    bool godmode = false;
    bool never_wanted = false;
    bool infinite_ammo = false;
    bool infinite_focus = false;
    bool vehicle_godmode = false;
    bool seatbelt = false;
    // Core self toggles. Absent keys in older settings files stay false.
    // noclip, freecam, and pause stay out of this set on purpose.
    bool infinite_stamina = false;
    bool infinite_breath = false;
    bool never_drown = false;
    bool infinite_health = false;
    bool bulletproof = false;
    bool fireproof = false;
    bool explosionproof = false;
    bool meleeproof = false;
    bool no_critical_hits = false;
    bool no_ragdoll = false;
    bool sprint_indoors = false;
    bool no_restricted_areas = false;
    int noclip_hotkey_vk = 0;      // 0 = Off (opt-in)
    int freecam_hotkey_vk = 0;     // 0 = Off (opt-in)
    int waypoint_tp_hotkey_vk = 0; // 0 = Off (opt-in)
    int heal_hotkey_vk = 0;        // 0 = Off (opt-in)
    int firstperson_hotkey_vk = 0; // 0 = Off (opt-in)
    bool criminal_profile_lock = false;
    std::uint32_t criminal_profile_lock_key = 0u;
    float criminal_profile_lock_value = 0.0f;
    int criminal_profile_lock_condition = 0;
    int criminal_profile_character = 0;

    [[nodiscard]] int speedometer_mode() const noexcept {
        if (!speedometer_enabled) {
            return 0;
        }
        return speed_use_mph ? 2 : 1;
    }

    void set_speedometer_mode(int mode) noexcept {
        if (mode == 1) {
            speedometer_enabled = true;
            speed_use_mph = false;
        } else if (mode == 2) {
            speedometer_enabled = true;
            speed_use_mph = true;
        } else {
            speedometer_enabled = false;
        }
    }
};

struct MenuProfileData {
    MenuSettings ui{};
    TrainerPreferences prefs{};
    std::vector<CustomBookmark> bookmarks;
    RowKeyBindingSet row_bindings{}; // Off and empty by default (issue #219).
    std::vector<StartupToggle> startup_toggles; // Toggle rows switched on once per launch.
};

[[nodiscard]] inline MenuSettings sanitize_menu_settings(MenuSettings s) {
    const MenuSettings defaults{};
    s.theme = std::clamp(s.theme, 0, static_cast<int>(ThemeId::Count) - 1);
    s.width = std::isfinite(s.width) ? std::clamp(s.width, 0.18f, 0.30f) : defaults.width;
    s.ui_scale = sanitize_ui_scale(s.ui_scale);
    s.font_scale = sanitize_font_scale(s.font_scale);
    s.menu_opacity = sanitize_menu_opacity(s.menu_opacity);
    s.pos_x = std::isfinite(s.pos_x) ? std::clamp(s.pos_x, 0.01f, 0.75f) : defaults.pos_x;
    s.pos_y = std::isfinite(s.pos_y) ? std::clamp(s.pos_y, 0.01f, 0.40f) : defaults.pos_y;
    const bool valid_vk =
        std::find(kAllowedToggleKeyVks.begin(), kAllowedToggleKeyVks.end(), s.toggle_vk) !=
        kAllowedToggleKeyVks.end();
    if (!valid_vk) {
        s.toggle_vk = defaults.toggle_vk;
    }
    s.gamepad_combo = std::clamp(s.gamepad_combo, 0, static_cast<int>(GamepadCombo::Count) - 1);
    s.language = sanitize_language_code(s.language);
    s.save_warning_mode = sanitize_save_warning_mode(static_cast<int>(s.save_warning_mode));
    return s;
}

[[nodiscard]] inline TrainerPreferences sanitize_trainer_prefs(TrainerPreferences p) noexcept {
    p.fast_run_mult = sanitize_fast_run_multiplier(p.fast_run_mult);
    p.boost_speed = std::isfinite(p.boost_speed)
        ? std::clamp(p.boost_speed, 30.0f, 150.0f)
        : 70.0f;
    p.longarm_carry_limit = std::clamp(p.longarm_carry_limit, 2, 50);
    p.noclip_speed = std::isfinite(p.noclip_speed)
        ? std::clamp(p.noclip_speed, 5.0f, 150.0f)
        : 35.0f;
    p.freecam_speed = std::isfinite(p.freecam_speed)
        ? std::clamp(p.freecam_speed, 5.0f, 150.0f)
        : 30.0f;
    p.noclip_hotkey_vk = sanitize_quick_hotkey_vk(p.noclip_hotkey_vk);
    p.freecam_hotkey_vk = sanitize_quick_hotkey_vk(p.freecam_hotkey_vk);
    p.waypoint_tp_hotkey_vk = sanitize_quick_hotkey_vk(p.waypoint_tp_hotkey_vk);
    p.heal_hotkey_vk = sanitize_quick_hotkey_vk(p.heal_hotkey_vk);
    p.firstperson_hotkey_vk = sanitize_quick_hotkey_vk(p.firstperson_hotkey_vk);
    p.criminal_profile_character = std::clamp(p.criminal_profile_character, 0, 2);
    if (!std::isfinite(p.criminal_profile_lock_value)) {
        p.criminal_profile_lock_value = 0.0f;
    } else {
        p.criminal_profile_lock_value = std::clamp(p.criminal_profile_lock_value, -100.0f, 10.0f);
    }
    p.criminal_profile_lock_condition = std::clamp(p.criminal_profile_lock_condition, 0, 3);
    return p;
}

namespace menu_settings_detail {

[[nodiscard]] inline std::string sanitize_bookmark_name(std::string_view raw) {
    std::string out;
    out.reserve(std::min<std::size_t>(raw.size(), 80u));
    for (char c : raw) {
        const auto uc = static_cast<unsigned char>(c);
        if (uc < 0x20u || uc == 0x7Fu) {
            continue;
        }
        out.push_back(c);
        if (out.size() >= 80u) {
            break;
        }
    }
    while (!out.empty() && std::isspace(static_cast<unsigned char>(out.front()))) {
        out.erase(out.begin());
    }
    while (!out.empty() && std::isspace(static_cast<unsigned char>(out.back()))) {
        out.pop_back();
    }
    return out;
}

[[nodiscard]] inline std::string escape_json(std::string_view s) {
    std::string out;
    out.reserve(s.size() + 8u);
    for (char c : s) {
        switch (c) {
            case '"':  out += "\\\""; break;
            case '\\': out += "\\\\"; break;
            case '\n': out += "\\n";  break;
            case '\r': out += "\\r";  break;
            case '\t': out += "\\t";  break;
            default: {
                const auto uc = static_cast<unsigned char>(c);
                if (uc >= 0x20u && uc != 0x7Fu) {
                    out.push_back(c);
                }
                break;
            }
        }
    }
    return out;
}

[[nodiscard]] inline bool parse_quoted_string(std::string_view text, std::size_t& pos, std::string& out) {
    if (pos >= text.size() || text[pos] != '"') {
        return false;
    }
    ++pos;
    std::string result;
    while (pos < text.size()) {
        const char c = text[pos++];
        if (c == '\\') {
            if (pos >= text.size()) {
                return false;
            }
            const char esc = text[pos++];
            switch (esc) {
                case 'n':  result.push_back('\n'); break;
                case 'r':  result.push_back('\r'); break;
                case 't':  result.push_back('\t'); break;
                case '"':  result.push_back('"');  break;
                case '\\': result.push_back('\\'); break;
                case '/':  result.push_back('/');  break;
                default:   result.push_back(esc);  break;
            }
        } else if (c == '"') {
            out = std::move(result);
            return true;
        } else {
            result.push_back(c);
        }
    }
    return false;
}

// Finds the matching closing delimiter ('}' or ']') for text[open_pos], respecting JSON strings & nesting.
[[nodiscard]] inline std::size_t find_matching_delim(std::string_view text,
                                                     std::size_t open_pos,
                                                     char open_ch,
                                                     char close_ch) noexcept {
    if (open_pos >= text.size() || text[open_pos] != open_ch) {
        return std::string_view::npos;
    }
    int depth = 0;
    bool in_string = false;
    for (std::size_t i = open_pos; i < text.size(); ++i) {
        const char c = text[i];
        if (in_string) {
            if (c == '\\') {
                ++i;
            } else if (c == '"') {
                in_string = false;
            }
            continue;
        }
        if (c == '"') {
            in_string = true;
        } else if (c == open_ch) {
            ++depth;
        } else if (c == close_ch) {
            --depth;
            if (depth == 0) {
                return i;
            }
        }
    }
    return std::string_view::npos;
}

// Locates the value start index immediately after `"<key>" :` at depth 1 inside a JSON object slice.
[[nodiscard]] inline std::size_t find_member_value_pos(std::string_view obj, std::string_view key) noexcept {
    if (obj.size() < 2u || obj.front() != '{' || obj.back() != '}') {
        return std::string_view::npos;
    }
    std::size_t pos = 1u;
    const std::size_t end = obj.size() - 1u;

    auto skip_ws = [&]() noexcept {
        while (pos < end && std::isspace(static_cast<unsigned char>(obj[pos]))) {
            ++pos;
        }
    };

    while (pos < end) {
        skip_ws();
        if (pos < end && obj[pos] == ',') {
            ++pos;
            skip_ws();
        }
        if (pos >= end || obj[pos] != '"') {
            return std::string_view::npos;
        }
        std::string found_key;
        if (!parse_quoted_string(obj, pos, found_key)) {
            return std::string_view::npos;
        }
        skip_ws();
        if (pos >= end || obj[pos] != ':') {
            return std::string_view::npos;
        }
        ++pos;
        skip_ws();
        if (pos >= end) {
            return std::string_view::npos;
        }
        if (found_key == key) {
            return pos;
        }
        // Skip this member's value so nested keys with the same name never collide.
        const char vc = obj[pos];
        if (vc == '"') {
            std::string ignored;
            if (!parse_quoted_string(obj, pos, ignored)) {
                return std::string_view::npos;
            }
        } else if (vc == '{') {
            const std::size_t close = find_matching_delim(obj, pos, '{', '}');
            if (close == std::string_view::npos) {
                return std::string_view::npos;
            }
            pos = close + 1u;
        } else if (vc == '[') {
            const std::size_t close = find_matching_delim(obj, pos, '[', ']');
            if (close == std::string_view::npos) {
                return std::string_view::npos;
            }
            pos = close + 1u;
        } else {
            while (pos < end && obj[pos] != ',' && obj[pos] != '}' &&
                   !std::isspace(static_cast<unsigned char>(obj[pos]))) {
                ++pos;
            }
        }
    }
    return std::string_view::npos;
}

[[nodiscard]] inline bool find_json_object(std::string_view parent,
                                           std::string_view key,
                                           std::string_view& out_obj) noexcept {
    const std::size_t vpos = find_member_value_pos(parent, key);
    if (vpos == std::string_view::npos || parent[vpos] != '{') {
        return false;
    }
    const std::size_t close = find_matching_delim(parent, vpos, '{', '}');
    if (close == std::string_view::npos) {
        return false;
    }
    out_obj = parent.substr(vpos, close - vpos + 1u);
    return true;
}

[[nodiscard]] inline bool find_json_array(std::string_view parent,
                                          std::string_view key,
                                          std::string_view& out_arr) noexcept {
    const std::size_t vpos = find_member_value_pos(parent, key);
    if (vpos == std::string_view::npos || parent[vpos] != '[') {
        return false;
    }
    const std::size_t close = find_matching_delim(parent, vpos, '[', ']');
    if (close == std::string_view::npos) {
        return false;
    }
    out_arr = parent.substr(vpos, close - vpos + 1u);
    return true;
}

[[nodiscard]] inline bool find_json_string(std::string_view obj,
                                           std::string_view key,
                                           std::string& out) {
    std::size_t vpos = find_member_value_pos(obj, key);
    if (vpos == std::string_view::npos) {
        return false;
    }
    return parse_quoted_string(obj, vpos, out);
}

[[nodiscard]] inline bool is_json_value_delim(char c) noexcept {
    return c == '\0' || c == ',' || c == '}' || c == ']' ||
           std::isspace(static_cast<unsigned char>(c)) != 0;
}

[[nodiscard]] inline bool find_json_number(std::string_view obj,
                                           std::string_view key,
                                           double& out) {
    const std::size_t vpos = find_member_value_pos(obj, key);
    if (vpos == std::string_view::npos || vpos >= obj.size()) {
        return false;
    }
    const char first = obj[vpos];
    if (first != '-' && (first < '0' || first > '9')) {
        return false;
    }
    // Reject non-JSON hex float literals accepted by strtod (e.g. 0x10, -0X10).
    const std::size_t digit_pos = (first == '-') ? (vpos + 1u) : vpos;
    if (digit_pos >= obj.size() || obj[digit_pos] < '0' || obj[digit_pos] > '9') {
        return false;
    }
    if (obj[digit_pos] == '0' && digit_pos + 1u < obj.size() &&
        (obj[digit_pos + 1u] == 'x' || obj[digit_pos + 1u] == 'X')) {
        return false;
    }
    const std::string tail(obj.substr(vpos));
    char* end_ptr = nullptr;
    const double val = std::strtod(tail.c_str(), &end_ptr);
    if (end_ptr == tail.c_str() || !is_json_value_delim(*end_ptr) || !std::isfinite(val)) {
        return false;
    }
    out = val;
    return true;
}

[[nodiscard]] inline bool try_double_to_int(double v, int& out) noexcept {
    if (!std::isfinite(v) ||
        v < static_cast<double>(std::numeric_limits<int>::min()) ||
        v > static_cast<double>(std::numeric_limits<int>::max())) {
        return false;
    }
    out = static_cast<int>(v);
    return true;
}

[[nodiscard]] inline bool try_double_to_u32(double v, std::uint32_t& out) noexcept {
    if (!std::isfinite(v) ||
        v < 0.0 ||
        v > static_cast<double>(std::numeric_limits<std::uint32_t>::max())) {
        return false;
    }
    out = static_cast<std::uint32_t>(v);
    return true;
}

[[nodiscard]] inline bool try_double_to_float(double v, float& out) noexcept {
    if (!std::isfinite(v) ||
        v < static_cast<double>(std::numeric_limits<float>::lowest()) ||
        v > static_cast<double>(std::numeric_limits<float>::max())) {
        return false;
    }
    const float f = static_cast<float>(v);
    if (!std::isfinite(f)) {
        return false;
    }
    out = f;
    return true;
}

[[nodiscard]] inline bool find_json_bool(std::string_view obj,
                                         std::string_view key,
                                         bool& out) {
    const std::size_t vpos = find_member_value_pos(obj, key);
    if (vpos == std::string_view::npos) {
        return false;
    }
    if (obj.substr(vpos, 4u) == "true" &&
        (vpos + 4u >= obj.size() || is_json_value_delim(obj[vpos + 4u]))) {
        out = true;
        return true;
    }
    if (obj.substr(vpos, 5u) == "false" &&
        (vpos + 5u >= obj.size() || is_json_value_delim(obj[vpos + 5u]))) {
        out = false;
        return true;
    }
    double num = 0.0;
    if (find_json_number(obj, key, num)) {
        out = (num != 0.0);
        return true;
    }
    return false;
}

inline void module_anchor_symbol() noexcept {}

#if defined(_WIN32) && !defined(PENGVIN_NATIVE)
[[nodiscard]] inline std::filesystem::path query_module_file_path(HMODULE mod) {
    std::wstring buf(512u, L'\0');
    for (;;) {
        const DWORD copied = ::GetModuleFileNameW(mod, buf.data(), static_cast<DWORD>(buf.size()));
        if (copied == 0u) {
            return {};
        }
        if (copied < buf.size() - 1u) {
            buf.resize(copied);
            return std::filesystem::path(std::move(buf));
        }
        if (buf.size() >= 32768u) {
            return {};
        }
        buf.resize(buf.size() * 2u);
    }
}
#endif

} // namespace menu_settings_detail

// One-shot. Only vise-menu.asi may clear the Insert-only default. Test executables
// that link this header leave that default in place.
inline void probe_menu_toggle_kerosene_asi() noexcept {
    if (g_menu_kerosene_probed.load(std::memory_order_acquire)) {
        return;
    }
    bool present = true;
#if defined(_WIN32) && !defined(PENGVIN_NATIVE)
    try {
        HMODULE self_mod = nullptr;
        if (::GetModuleHandleExW(
                GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
                reinterpret_cast<LPCWSTR>(&menu_settings_detail::module_anchor_symbol),
                &self_mod) != 0 &&
            self_mod != nullptr) {
            const auto module_path = menu_settings_detail::query_module_file_path(self_mod);
            if (module_filename_is_vise_menu_asi(module_path.filename().wstring())) {
                present = kerosene_asi_beside_module(module_path);
            }
        }
    } catch (...) {
        present = true;
    }
#endif
    g_menu_kerosene_coexists.store(present ? 1 : 0, std::memory_order_relaxed);
    g_menu_kerosene_probed.store(true, std::memory_order_release);
}

namespace menu_settings_detail {

[[nodiscard]] inline bool is_safe_settings_path(const std::filesystem::path& path) noexcept {
    if (path.empty()) {
        return false;
    }
    const auto fname = path.filename();
    if (fname.empty() || fname == L"." || fname == L"..") {
        return false;
    }
    // Reject explicit parent-traversal segments in the provided path.
    for (const auto& part : path) {
        if (part == L"..") {
            return false;
        }
    }
    std::error_code ec;
    if (path.has_parent_path()) {
        const auto parent = path.parent_path();
        // status() follows links. A symlink (or Wine reparse) parent that
        // resolves to a real directory is a valid settings location. The
        // settings file itself is still rejected when it is a link.
        const auto pst = std::filesystem::status(parent, ec);
        if (!ec && pst.type() != std::filesystem::file_type::not_found &&
            !std::filesystem::is_directory(pst)) {
            return false;
        }
    }
    ec.clear();
    const auto fst = std::filesystem::symlink_status(path, ec);
    if (!ec && fst.type() != std::filesystem::file_type::not_found) {
        if (std::filesystem::is_symlink(fst) || !std::filesystem::is_regular_file(fst)) {
            return false;
        }
    }
    return true;
}

// Writes `content` atomically by writing `<target>.tmp` and renaming over `<target>`.
// Ensures game crashes mid-write never corrupt saved settings or bookmarks.
[[nodiscard]] inline bool atomic_write_text_file(const std::filesystem::path& target,
                                                 std::string_view content) {
    if (!is_safe_settings_path(target)) {
        return false;
    }

    std::error_code ec;
    if (target.has_parent_path()) {
        const auto parent = target.parent_path();
        std::filesystem::create_directories(parent, ec);
        if (ec) {
            return false;
        }
        const auto pst = std::filesystem::status(parent, ec);
        if (ec || !std::filesystem::is_directory(pst)) {
            return false;
        }
    }

    static std::atomic<std::uint64_t> s_tmp_counter{0u};
    const std::uint64_t tmp_id = s_tmp_counter.fetch_add(1u, std::memory_order_relaxed) + 1u;
    std::filesystem::path tmp = target;
    tmp += L".tmp.";
    tmp += std::to_string(tmp_id);

    ec.clear();
    const auto tst = std::filesystem::symlink_status(tmp, ec);
    if (!ec && tst.type() != std::filesystem::file_type::not_found) {
        if (std::filesystem::is_symlink(tst) || std::filesystem::is_directory(tst)) {
            return false;
        }
    }

    {
        std::ofstream ofs(tmp, std::ios::binary | std::ios::trunc);
        if (!ofs) {
            return false;
        }
        ofs.write(content.data(), static_cast<std::streamsize>(content.size()));
        ofs.flush();
        if (!ofs.good()) {
            ofs.close();
            std::filesystem::remove(tmp, ec);
            return false;
        }
    }

#ifdef _WIN32
    // MOVEFILE_WRITE_THROUGH is rejected by Wine (ERROR_INVALID_PARAMETER /
    // ERROR_NOT_SUPPORTED). Fall back to replace, then ReplaceFile, then copy.
    auto try_move = [&](DWORD flags) noexcept -> bool {
        return ::MoveFileExW(tmp.c_str(), target.c_str(), flags) != 0;
    };
    bool moved = false;
    for (int attempt = 0; attempt < 64; ++attempt) {
        if (try_move(MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH)) {
            moved = true;
            break;
        }
        const DWORD err = ::GetLastError();
        if (err == ERROR_INVALID_PARAMETER || err == ERROR_NOT_SUPPORTED ||
            err == ERROR_CALL_NOT_IMPLEMENTED) {
            moved = try_move(MOVEFILE_REPLACE_EXISTING);
            break;
        }
        if (err != ERROR_SHARING_VIOLATION && err != ERROR_ACCESS_DENIED) {
            break;
        }
        ::Sleep(attempt < 8 ? 0u : 1u);
    }
    if (!moved &&
        ::ReplaceFileW(target.c_str(), tmp.c_str(), nullptr, REPLACEFILE_IGNORE_MERGE_ERRORS,
                       nullptr, nullptr) != 0) {
        moved = true;
    }
    if (!moved && ::CopyFileW(tmp.c_str(), target.c_str(), FALSE) != 0) {
        ::DeleteFileW(tmp.c_str());
        moved = true;
    }
    if (!moved) {
        std::filesystem::remove(tmp, ec);
        return false;
    }
    return true;
#else
    std::filesystem::rename(tmp, target, ec);
    if (ec) {
        std::error_code target_ec;
        const auto target_status = std::filesystem::symlink_status(target, target_ec);
        if (!target_ec && std::filesystem::is_regular_file(target_status) &&
            !std::filesystem::is_symlink(target_status)) {
            std::filesystem::remove(target, ec);
            ec.clear();
            std::filesystem::rename(tmp, target, ec);
        }
    }
    if (ec) {
        std::filesystem::remove(tmp, ec);
        return false;
    }
    return true;
#endif
}

[[nodiscard]] inline bool settings_filename_ieq(const std::filesystem::path& left,
                                                const std::filesystem::path& right) {
    const std::wstring a = left.wstring();
    const std::wstring b = right.wstring();
    if (a.size() != b.size()) {
        return false;
    }
    for (std::size_t i = 0u; i < a.size(); ++i) {
        wchar_t ca = a[i];
        wchar_t cb = b[i];
        if (ca >= L'A' && ca <= L'Z') {
            ca = static_cast<wchar_t>(ca - L'A' + L'a');
        }
        if (cb >= L'A' && cb <= L'Z') {
            cb = static_cast<wchar_t>(cb - L'A' + L'a');
        }
        if (ca != cb) {
            return false;
        }
    }
    return true;
}

// Exact path missing: adopt a same-directory file whose name matches ignoring case.
inline void retarget_settings_filename_case(std::filesystem::path& file_path) {
    std::error_code ec;
    if (file_path.empty() || (std::filesystem::exists(file_path, ec) && !ec)) {
        return;
    }
    const auto parent = file_path.parent_path();
    if (parent.empty()) {
        return;
    }
    const auto want = file_path.filename();
    ec.clear();
    for (std::filesystem::directory_iterator it(parent, ec), end; !ec && it != end; it.increment(ec)) {
        std::error_code file_ec;
        if (!it->is_regular_file(file_ec) || file_ec) {
            continue;
        }
        if (settings_filename_ieq(it->path().filename(), want)) {
            file_path = it->path();
            return;
        }
    }
}

// Keep every complete top-level member of a cut-off object and close the root.
// Returns false when the text already closes, or when nothing complete can be kept.
[[nodiscard]] inline bool repair_truncated_json_object(std::string_view raw, std::string& repaired) {
    std::size_t start = 0u;
    while (start < raw.size() && std::isspace(static_cast<unsigned char>(raw[start]))) {
        ++start;
    }
    if (start >= raw.size() || raw[start] != '{') {
        return false;
    }
    bool in_string = false;
    bool escape = false;
    int depth = 0;
    bool saw_complete = false;
    std::size_t last_complete = start + 1u;
    for (std::size_t i = start; i < raw.size(); ++i) {
        const char c = raw[i];
        if (in_string) {
            if (escape) {
                escape = false;
                continue;
            }
            if (c == '\\') {
                escape = true;
                continue;
            }
            if (c == '"') {
                in_string = false;
            }
            continue;
        }
        if (c == '"') {
            in_string = true;
            continue;
        }
        if (c == '{' || c == '[') {
            ++depth;
            continue;
        }
        if (c != '}' && c != ']') {
            continue;
        }
        if (depth <= 0) {
            return false;
        }
        --depth;
        if (depth == 0 && c == '}') {
            return false;
        }
        if (depth == 1) {
            saw_complete = true;
            last_complete = i + 1u;
        }
    }
    if (!saw_complete) {
        return false;
    }
    std::size_t end = last_complete;
    while (end > start + 1u) {
        const char tail = raw[end - 1u];
        if (tail != ' ' && tail != '\t' && tail != '\n' && tail != '\r' && tail != ',') {
            break;
        }
        --end;
    }
    repaired.assign(raw.data() + start, end - start);
    repaired.push_back('}');
    return true;
}

} // namespace menu_settings_detail

// Resolves `vise-menu-settings.json` next to `vise-menu.asi` (module_file_path),
// falling back to `<fallback_dir>/vise-menu-settings.json`.
[[nodiscard]] inline std::filesystem::path resolve_settings_path_from_paths(
    const std::filesystem::path& module_file_path,
    const std::filesystem::path& fallback_dir) {
    if (!module_file_path.empty()) {
        const auto mod_dir = module_file_path.parent_path();
        if (!mod_dir.empty()) {
            return mod_dir / kSettingsFileName;
        }
    }
    if (!fallback_dir.empty()) {
        return fallback_dir / kSettingsFileName;
    }
    return {};
}

[[nodiscard]] inline std::filesystem::path resolve_default_settings_path() {
    std::filesystem::path fallback_dir;
#if defined(_WIN32) && !defined(PENGVIN_NATIVE)
    wchar_t* local_app_data = nullptr;
    std::size_t len = 0u;
    if (_wdupenv_s(&local_app_data, &len, L"LOCALAPPDATA") == 0 && local_app_data != nullptr) {
        fallback_dir = std::filesystem::path(local_app_data) / L"VISE";
        std::free(local_app_data);
    } else {
        std::error_code ec;
        fallback_dir = std::filesystem::temp_directory_path(ec) / L"VISE";
    }

    HMODULE self_mod = nullptr;
    std::filesystem::path module_path;
    if (::GetModuleHandleExW(
            GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
            reinterpret_cast<LPCWSTR>(&menu_settings_detail::module_anchor_symbol),
            &self_mod) != 0 &&
        self_mod != nullptr) {
        module_path = menu_settings_detail::query_module_file_path(self_mod);
    }
    return resolve_settings_path_from_paths(module_path, fallback_dir);
#else
    // PengVIn: settings live in VISE's data folder; the install folder is read-only assets.
    fallback_dir = vise_menu::platform::data_dir();
    return resolve_settings_path_from_paths({}, fallback_dir);
#endif
}

// "row_key_bindings" member of vise-menu-settings.json (issue #219):
//   "row_key_bindings": {
//     "enabled": false,
//     "items": [ {"row": "self/godmode", "key": "Ctrl+F9", "when": "always", "label": "Godmode"} ]
//   },
// Keys use the names in row_key_bindings.hpp; "when" is always / on_foot /
// in_vehicle. Ids of rows that no longer exist are kept as they are.
[[nodiscard]] inline std::string serialize_row_key_bindings_json(const RowKeyBindingSet& raw) {
    const RowKeyBindingSet set = sanitize_row_key_bindings(raw);
    std::string out;
    out += "  \"row_key_bindings\": {\n";
    out += "    \"enabled\": ";
    out += set.enabled ? "true" : "false";
    out += ",\n    \"items\": [";
    for (std::size_t i = 0u; i < set.items.size(); ++i) {
        const RowKeyBinding& b = set.items[i];
        out += (i == 0u) ? "\n" : ",\n";
        out += "      {\"row\": \"";
        out += menu_settings_detail::escape_json(b.row_id);
        out += "\", \"key\": \"";
        out += menu_settings_detail::escape_json(format_key_chord(b.chord));
        out += "\", \"when\": \"";
        out += bind_condition_token(b.condition);
        out += "\", \"label\": \"";
        out += menu_settings_detail::escape_json(b.label);
        out += "\"}";
    }
    out += set.items.empty() ? "]\n" : "\n    ]\n";
    out += "  },\n";
    return out;
}

// "startup_toggles" member of vise-menu-settings.json:
//   "startup_toggles": [ {"row": "self/super_jump", "label": "Super Jump"} ],
[[nodiscard]] inline std::string serialize_startup_toggles_json(const std::vector<StartupToggle>& raw) {
    const std::vector<StartupToggle> items = sanitize_startup_toggles(raw);
    std::string out = "  \"startup_toggles\": [";
    for (std::size_t i = 0u; i < items.size(); ++i) {
        out += (i == 0u) ? "\n" : ",\n";
        out += "    {\"row\": \"" + menu_settings_detail::escape_json(items[i].row_id) +
               "\", \"label\": \"" + menu_settings_detail::escape_json(items[i].label) + "\"}";
    }
    out += items.empty() ? "],\n" : "\n  ],\n";
    return out;
}

// Never fails: bad items are skipped. `arr` includes its brackets.
[[nodiscard]] inline std::vector<StartupToggle> parse_startup_toggles_json(std::string_view arr) {
    std::vector<StartupToggle> items;
    std::size_t pos = 1u;
    while (items.size() < kMaxStartupToggles * 2u) {
        pos = arr.find('{', pos);
        if (pos == std::string_view::npos) {
            break;
        }
        const std::size_t close = menu_settings_detail::find_matching_delim(arr, pos, '{', '}');
        if (close == std::string_view::npos) {
            break;
        }
        const std::string_view item = arr.substr(pos, close - pos + 1u);
        pos = close + 1u;
        StartupToggle t{};
        if (menu_settings_detail::find_json_string(item, "row", t.row_id)) {
            (void)menu_settings_detail::find_json_string(item, "label", t.label);
            items.push_back(std::move(t));
        }
    }
    return sanitize_startup_toggles(std::move(items));
}

// Never fails: bad items are skipped, the rest is sanitised.
[[nodiscard]] inline RowKeyBindingSet parse_row_key_bindings_json(std::string_view obj) {
    RowKeyBindingSet set{};
    bool bval = false;
    if (menu_settings_detail::find_json_bool(obj, "enabled", bval)) {
        set.enabled = bval;
    }
    std::string_view arr;
    if (!menu_settings_detail::find_json_array(obj, "items", arr)) {
        return sanitize_row_key_bindings(std::move(set));
    }
    std::size_t pos = 1u;
    const std::size_t arr_end = arr.size() - 1u;
    // Read a few past the cap so duplicates or bad items do not hide good ones.
    while (pos < arr_end && set.items.size() < kMaxRowKeyBindings * 2u) {
        while (pos < arr_end && arr[pos] != '{') {
            ++pos;
        }
        if (pos >= arr_end) {
            break;
        }
        const std::size_t close = menu_settings_detail::find_matching_delim(arr, pos, '{', '}');
        if (close == std::string_view::npos || close >= arr_end) {
            break;
        }
        const std::string_view item = arr.substr(pos, close - pos + 1u);
        pos = close + 1u;
        RowKeyBinding b{};
        std::string key;
        if (!menu_settings_detail::find_json_string(item, "row", b.row_id) ||
            !menu_settings_detail::find_json_string(item, "key", key)) {
            continue;
        }
        const auto chord = parse_key_chord(key);
        if (!chord) {
            continue;
        }
        b.chord = *chord;
        std::string when;
        if (menu_settings_detail::find_json_string(item, "when", when)) {
            b.condition = parse_bind_condition(when);
        }
        (void)menu_settings_detail::find_json_string(item, "label", b.label);
        set.items.push_back(std::move(b));
    }
    return sanitize_row_key_bindings(std::move(set));
}

// Persistent, dependency-free JSON profile store for VISE Menu settings, favorite
// tuning sliders, and up to 64 custom Leonida teleport bookmarks.
class MenuSettingsStore {
public:
    static constexpr std::size_t kMaxBookmarks = kMaxCustomBookmarks;

    MenuSettingsStore() : file_path_(resolve_default_settings_path()) {}

    explicit MenuSettingsStore(std::filesystem::path file_path)
        : file_path_(std::move(file_path)) {}

    void set_path(std::filesystem::path file_path) {
        file_path_ = std::move(file_path);
    }

    [[nodiscard]] const std::filesystem::path& path() const noexcept {
        return file_path_;
    }

    [[nodiscard]] const MenuProfileData& data() const noexcept {
        return data_;
    }

    void set_data(MenuProfileData profile) {
        profile.ui = sanitize_menu_settings(profile.ui);
        profile.prefs = sanitize_trainer_prefs(profile.prefs);
        std::vector<CustomBookmark> clean_bms;
        clean_bms.reserve(std::min<std::size_t>(profile.bookmarks.size(), kMaxBookmarks));
        for (auto& bm : profile.bookmarks) {
            if (clean_bms.size() >= kMaxBookmarks) {
                break;
            }
            if (!std::isfinite(bm.x) || !std::isfinite(bm.y) || !std::isfinite(bm.z)) {
                continue;
            }
            bm.x = std::clamp(bm.x, -50000.0f, 50000.0f);
            bm.y = std::clamp(bm.y, -50000.0f, 50000.0f);
            bm.z = std::clamp(bm.z, -50000.0f, 50000.0f);
            bm.heading_rad = normalize_heading_rad(bm.heading_rad);
            bm.name = menu_settings_detail::sanitize_bookmark_name(bm.name);
            if (bm.name.empty()) {
                bm.name = std::string(classify_leonida_region(bm.x, bm.y)) + " #" +
                          std::to_string(clean_bms.size() + 1u);
            }
            clean_bms.push_back(std::move(bm));
        }
        profile.bookmarks = std::move(clean_bms);
        profile.row_bindings = sanitize_row_key_bindings(std::move(profile.row_bindings));
        profile.startup_toggles = sanitize_startup_toggles(std::move(profile.startup_toggles));
        data_ = std::move(profile);
    }

    void reset_settings_to_defaults(bool keep_bookmarks = true) {
        data_.ui = MenuSettings{};
        data_.prefs = TrainerPreferences{};
        if (!keep_bookmarks) {
            data_.bookmarks.clear();
        }
    }

    // Generates a unique auto-name using the Leonida region and sequential index,
    // e.g. "Vice City #1", "Port Gellhorn #2".
    [[nodiscard]] std::string make_auto_bookmark_name(float x, float y) const {
        const std::string region(classify_leonida_region(x, y));
        std::size_t idx = data_.bookmarks.size() + 1u;
        for (std::size_t attempt = 0u; attempt < kMaxBookmarks + 16u; ++attempt) {
            const std::string candidate = region + " #" + std::to_string(idx);
            const bool exists = std::any_of(
                data_.bookmarks.begin(), data_.bookmarks.end(),
                [&](const CustomBookmark& b) { return b.name == candidate; });
            if (!exists) {
                return candidate;
            }
            ++idx;
        }
        return region + " #" + std::to_string(idx);
    }

    // Appends a custom teleport bookmark (up to kMaxBookmarks = 64).
    // Returns the stored bookmark, or std::nullopt if coordinates are non-finite or cap is reached.
    [[nodiscard]] std::optional<CustomBookmark> add_bookmark(float x,
                                                             float y,
                                                             float z,
                                                             float heading_rad,
                                                             std::string name = {}) {
        if (!std::isfinite(x) || !std::isfinite(y) || !std::isfinite(z)) {
            return std::nullopt;
        }
        if (data_.bookmarks.size() >= kMaxBookmarks) {
            return std::nullopt;
        }
        CustomBookmark bm{};
        bm.x = std::clamp(x, -50000.0f, 50000.0f);
        bm.y = std::clamp(y, -50000.0f, 50000.0f);
        bm.z = std::clamp(z, -50000.0f, 50000.0f);
        bm.heading_rad = normalize_heading_rad(heading_rad);
        bm.name = menu_settings_detail::sanitize_bookmark_name(name);
        if (bm.name.empty()) {
            bm.name = make_auto_bookmark_name(x, y);
        }
        data_.bookmarks.push_back(bm);
        return bm;
    }

    bool delete_bookmark(std::size_t index, std::string* out_removed_name = nullptr) {
        if (index >= data_.bookmarks.size()) {
            return false;
        }
        if (out_removed_name != nullptr) {
            *out_removed_name = data_.bookmarks[index].name;
        }
        data_.bookmarks.erase(data_.bookmarks.begin() + static_cast<std::ptrdiff_t>(index));
        return true;
    }

    bool delete_last_bookmark(std::string* out_removed_name = nullptr) {
        if (data_.bookmarks.empty()) {
            return false;
        }
        return delete_bookmark(data_.bookmarks.size() - 1u, out_removed_name);
    }

    void clear_bookmarks() noexcept {
        data_.bookmarks.clear();
    }

    [[nodiscard]] const std::vector<CustomBookmark>& bookmarks() const noexcept {
        return data_.bookmarks;
    }

    [[nodiscard]] std::string serialize_json() const {
        const MenuSettings ui = sanitize_menu_settings(data_.ui);
        const TrainerPreferences pr = sanitize_trainer_prefs(data_.prefs);

        char ui_buf[1600]{};
        const std::string esc_lang = menu_settings_detail::escape_json(ui.language);
        const char* const warning_mode = save_warning_mode_label(ui.save_warning_mode);
        std::snprintf(ui_buf, sizeof(ui_buf),
                      "  \"ui\": {\n"
                      "    \"theme\": %d,\n"
                      "    \"pos_x\": %.4f,\n"
                      "    \"pos_y\": %.4f,\n"
                      "    \"width\": %.4f,\n"
                      "    \"ui_scale\": %.2f,\n"
                      "    \"font_scale\": %.2f,\n"
                      "    \"menu_opacity\": %.2f,\n"
                      "    \"toggle_vk\": %d,\n"
                      "    \"picture_previews\": %s,\n"
                      "    \"show_telemetry_hud\": %s,\n"
                      "    \"show_perf_hud\": %s,\n"
                      "    \"lock_game_input\": %s,\n"
                      "    \"gamepad_enabled\": %s,\n"
                      "    \"gamepad_combo\": %d,\n"
                      "    \"sound_haptics\": %s,\n"
                      "    \"live_hover_previews\": %s,\n"
                      "    \"pause_quit_row\": %s,\n"
                      "    \"script_windows\": %s,\n"
                      "    \"spawn_without_tracker\": %s,\n"
                      "    \"control_pipe_enabled\": %s,\n"
                      "    \"save_warning_mode\": \"%s\",\n"
                      "    \"language\": \"%s\"\n"
                      "  },\n",
                      ui.theme,
                      static_cast<double>(ui.pos_x),
                      static_cast<double>(ui.pos_y),
                      static_cast<double>(ui.width),
                      static_cast<double>(ui.ui_scale),
                      static_cast<double>(ui.font_scale),
                      static_cast<double>(ui.menu_opacity),
                      ui.toggle_vk,
                      ui.picture_previews ? "true" : "false",
                      ui.show_telemetry_hud ? "true" : "false",
                      ui.show_perf_hud ? "true" : "false",
                      ui.lock_game_input ? "true" : "false",
                      ui.gamepad_enabled ? "true" : "false",
                      ui.gamepad_combo,
                      ui.sound_haptics ? "true" : "false",
                      ui.live_hover_previews ? "true" : "false",
                      ui.pause_quit_row ? "true" : "false",
                      ui.script_windows ? "true" : "false",
                      ui.spawn_without_tracker ? "true" : "false",
                      ui.control_pipe_enabled ? "true" : "false",
                      warning_mode,
                      esc_lang.c_str());

        char tuning_buf[4096]{};
        std::snprintf(tuning_buf, sizeof(tuning_buf),
                      "  \"tuning\": {\n"
                      "    \"speedometer_enabled\": %s,\n"
                      "    \"speed_use_mph\": %s,\n"
                      "    \"fast_run_mult\": %.2f,\n"
                      "    \"super_jump\": %s,\n"
                      "    \"boost_speed\": %.1f,\n"
                      "    \"longarm_carry_limit\": %d,\n"
                      "    \"noclip_speed\": %.1f,\n"
                      "    \"freecam_speed\": %.1f,\n"
                      "    \"save_toggles\": %s,\n"
                      "    \"save_protection\": %s,\n"
                      "    \"godmode\": %s,\n"
                      "    \"never_wanted\": %s,\n"
                      "    \"infinite_ammo\": %s,\n"
                      "    \"infinite_focus\": %s,\n"
                      "    \"vehicle_godmode\": %s,\n"
                      "    \"seatbelt\": %s,\n"
                      "    \"infinite_stamina\": %s,\n"
                      "    \"infinite_breath\": %s,\n"
                      "    \"never_drown\": %s,\n"
                      "    \"infinite_health\": %s,\n"
                      "    \"bulletproof\": %s,\n"
                      "    \"fireproof\": %s,\n"
                      "    \"explosionproof\": %s,\n"
                      "    \"meleeproof\": %s,\n"
                      "    \"no_critical_hits\": %s,\n"
                      "    \"no_ragdoll\": %s,\n"
                      "    \"sprint_indoors\": %s,\n"
                      "    \"no_restricted_areas\": %s,\n"
                      "    \"noclip_hotkey_vk\": %d,\n"
                      "    \"freecam_hotkey_vk\": %d,\n"
                      "    \"waypoint_tp_hotkey_vk\": %d,\n"
                      "    \"heal_hotkey_vk\": %d,\n"
                      "    \"firstperson_hotkey_vk\": %d,\n"
                      "    \"criminal_profile_lock\": %s,\n"
                      "    \"criminal_profile_lock_key\": %u,\n"
                      "    \"criminal_profile_lock_value\": %.2f,\n"
                      "    \"criminal_profile_lock_condition\": %d,\n"
                      "    \"criminal_profile_character\": %d\n"
                      "  },\n",
                      pr.speedometer_enabled ? "true" : "false",
                      pr.speed_use_mph ? "true" : "false",
                      static_cast<double>(pr.fast_run_mult),
                      pr.super_jump ? "true" : "false",
                      static_cast<double>(pr.boost_speed),
                      pr.longarm_carry_limit,
                      static_cast<double>(pr.noclip_speed),
                      static_cast<double>(pr.freecam_speed),
                      pr.save_toggles ? "true" : "false",
                      pr.save_protection ? "true" : "false",
                      pr.godmode ? "true" : "false",
                      pr.never_wanted ? "true" : "false",
                      pr.infinite_ammo ? "true" : "false",
                      pr.infinite_focus ? "true" : "false",
                      pr.vehicle_godmode ? "true" : "false",
                      pr.seatbelt ? "true" : "false",
                      pr.infinite_stamina ? "true" : "false",
                      pr.infinite_breath ? "true" : "false",
                      pr.never_drown ? "true" : "false",
                      pr.infinite_health ? "true" : "false",
                      pr.bulletproof ? "true" : "false",
                      pr.fireproof ? "true" : "false",
                      pr.explosionproof ? "true" : "false",
                      pr.meleeproof ? "true" : "false",
                      pr.no_critical_hits ? "true" : "false",
                      pr.no_ragdoll ? "true" : "false",
                      pr.sprint_indoors ? "true" : "false",
                      pr.no_restricted_areas ? "true" : "false",
                      pr.noclip_hotkey_vk,
                      pr.freecam_hotkey_vk,
                      pr.waypoint_tp_hotkey_vk,
                      pr.heal_hotkey_vk,
                      pr.firstperson_hotkey_vk,
                      pr.criminal_profile_lock ? "true" : "false",
                      pr.criminal_profile_lock_key,
                      static_cast<double>(pr.criminal_profile_lock_value),
                      pr.criminal_profile_lock_condition,
                      pr.criminal_profile_character);

        std::ostringstream os;
        os << "{\n"
           << "  \"version\": 1,\n"
           << ui_buf
           << tuning_buf
           << serialize_row_key_bindings_json(data_.row_bindings)
           << serialize_startup_toggles_json(data_.startup_toggles)
           << "  \"bookmarks\": [\n";

        const std::size_t count = std::min<std::size_t>(data_.bookmarks.size(), kMaxBookmarks);
        for (std::size_t i = 0u; i < count; ++i) {
            const auto& bm = data_.bookmarks[i];
            const float sx = std::isfinite(bm.x) ? std::clamp(bm.x, -50000.0f, 50000.0f) : 0.0f;
            const float sy = std::isfinite(bm.y) ? std::clamp(bm.y, -50000.0f, 50000.0f) : 0.0f;
            const float sz = std::isfinite(bm.z) ? std::clamp(bm.z, -50000.0f, 50000.0f) : 0.0f;
            const float sh = normalize_heading_rad(bm.heading_rad);
            char coord_buf[256]{};
            std::snprintf(coord_buf, sizeof(coord_buf),
                          "\"x\": %.3f, \"y\": %.3f, \"z\": %.3f, \"heading_rad\": %.4f",
                          static_cast<double>(sx),
                          static_cast<double>(sy),
                          static_cast<double>(sz),
                          static_cast<double>(sh));
            os << "    {\"name\": \"" << menu_settings_detail::escape_json(bm.name) << "\", "
               << coord_buf << "}";
            if (i + 1u < count) {
                os << ",";
            }
            os << "\n";
        }
        os << "  ]\n"
           << "}\n";
        return os.str();
    }

    [[nodiscard]] static bool parse_json(std::string_view raw, MenuProfileData& out) {
        std::string repaired;
        if (menu_settings_detail::repair_truncated_json_object(raw, repaired)) {
            raw = repaired;
        }
        std::size_t start = 0u;
        while (start < raw.size() && std::isspace(static_cast<unsigned char>(raw[start]))) {
            ++start;
        }
        std::size_t end = raw.size();
        while (end > start && std::isspace(static_cast<unsigned char>(raw[end - 1u]))) {
            --end;
        }
        if (end <= start || raw[start] != '{' || raw[end - 1u] != '}') {
            return false;
        }

        const std::string_view root = raw.substr(start, end - start);
        const std::size_t matching_end = menu_settings_detail::find_matching_delim(root, 0u, '{', '}');
        if (matching_end == std::string_view::npos || matching_end != root.size() - 1u) {
            return false;
        }

        MenuProfileData parsed{};
        bool recognized = false;

        auto parse_ui_fields = [&](std::string_view obj) {
            double num = 0.0;
            bool bval = false;
            if (menu_settings_detail::find_json_number(obj, "theme", num)) {
                (void)menu_settings_detail::try_double_to_int(num, parsed.ui.theme);
                recognized = true;
            }
            if (menu_settings_detail::find_json_number(obj, "pos_x", num)) {
                (void)menu_settings_detail::try_double_to_float(num, parsed.ui.pos_x);
                recognized = true;
            }
            if (menu_settings_detail::find_json_number(obj, "pos_y", num)) {
                (void)menu_settings_detail::try_double_to_float(num, parsed.ui.pos_y);
                recognized = true;
            }
            if (menu_settings_detail::find_json_number(obj, "width", num)) {
                (void)menu_settings_detail::try_double_to_float(num, parsed.ui.width);
                recognized = true;
            }
            if (menu_settings_detail::find_json_number(obj, "ui_scale", num)) {
                (void)menu_settings_detail::try_double_to_float(num, parsed.ui.ui_scale);
                recognized = true;
            }
            if (menu_settings_detail::find_json_number(obj, "font_scale", num)) {
                (void)menu_settings_detail::try_double_to_float(num, parsed.ui.font_scale);
                recognized = true;
            }
            if (menu_settings_detail::find_json_number(obj, "menu_opacity", num)) {
                (void)menu_settings_detail::try_double_to_float(num, parsed.ui.menu_opacity);
                recognized = true;
            }
            if (menu_settings_detail::find_json_number(obj, "toggle_vk", num)) {
                (void)menu_settings_detail::try_double_to_int(num, parsed.ui.toggle_vk);
                recognized = true;
            }
            if (menu_settings_detail::find_json_bool(obj, "picture_previews", bval)) {
                parsed.ui.picture_previews = bval;
                recognized = true;
            }
            if (menu_settings_detail::find_json_bool(obj, "show_telemetry_hud", bval)) {
                parsed.ui.show_telemetry_hud = bval;
                recognized = true;
            }
            if (menu_settings_detail::find_json_bool(obj, "show_perf_hud", bval)) {
                parsed.ui.show_perf_hud = bval;
                recognized = true;
            }
            if (menu_settings_detail::find_json_bool(obj, "lock_game_input", bval)) {
                parsed.ui.lock_game_input = bval;
                recognized = true;
            }
            if (menu_settings_detail::find_json_bool(obj, "gamepad_enabled", bval)) {
                parsed.ui.gamepad_enabled = bval;
                recognized = true;
            }
            if (menu_settings_detail::find_json_number(obj, "gamepad_combo", num)) {
                (void)menu_settings_detail::try_double_to_int(num, parsed.ui.gamepad_combo);
                recognized = true;
            }
            if (menu_settings_detail::find_json_bool(obj, "sound_haptics", bval)) {
                parsed.ui.sound_haptics = bval;
                recognized = true;
            }
            if (menu_settings_detail::find_json_bool(obj, "live_hover_previews", bval)) {
                parsed.ui.live_hover_previews = bval;
                recognized = true;
            }
            if (menu_settings_detail::find_json_bool(obj, "pause_quit_row", bval)) {
                parsed.ui.pause_quit_row = bval;
                recognized = true;
            }
            if (menu_settings_detail::find_json_bool(obj, "script_windows", bval)) {
                parsed.ui.script_windows = bval;
                recognized = true;
            }
            if (menu_settings_detail::find_json_bool(obj, "spawn_without_tracker", bval)) {
                parsed.ui.spawn_without_tracker = bval;
                recognized = true;
            }
            if (menu_settings_detail::find_json_bool(obj, "control_pipe_enabled", bval)) {
                parsed.ui.control_pipe_enabled = bval;
                recognized = true;
            }
            std::string sval;
            if (menu_settings_detail::find_json_string(obj, "language", sval)) {
                parsed.ui.language = sanitize_language_code(sval);
                recognized = true;
            }
            std::string warning_mode;
            if (menu_settings_detail::find_json_string(obj, "save_warning_mode", warning_mode)) {
                parsed.ui.save_warning_mode = save_warning_mode_from_text(warning_mode);
                recognized = true;
            } else if (menu_settings_detail::find_json_number(obj, "save_warning_mode", num)) {
                int mode_i = 0;
                if (menu_settings_detail::try_double_to_int(num, mode_i)) {
                    parsed.ui.save_warning_mode = sanitize_save_warning_mode(mode_i);
                }
                recognized = true;
            }
        };

        std::string_view ui_obj;
        if (menu_settings_detail::find_json_object(root, "ui", ui_obj)) {
            recognized = true;
            parse_ui_fields(ui_obj);
        } else {
            // Backward compatibility with flat vise-menu.json layout.
            parse_ui_fields(root);
        }

        std::string_view tuning_obj;
        if (menu_settings_detail::find_json_object(root, "tuning", tuning_obj)) {
            recognized = true;
            double num = 0.0;
            bool bval = false;
            if (menu_settings_detail::find_json_bool(tuning_obj, "speedometer_enabled", bval)) {
                parsed.prefs.speedometer_enabled = bval;
            }
            if (menu_settings_detail::find_json_bool(tuning_obj, "speed_use_mph", bval)) {
                parsed.prefs.speed_use_mph = bval;
            }
            if (menu_settings_detail::find_json_number(tuning_obj, "fast_run_mult", num)) {
                (void)menu_settings_detail::try_double_to_float(num, parsed.prefs.fast_run_mult);
            }
            if (menu_settings_detail::find_json_bool(tuning_obj, "super_jump", bval)) {
                parsed.prefs.super_jump = bval;
            }
            if (menu_settings_detail::find_json_number(tuning_obj, "boost_speed", num)) {
                (void)menu_settings_detail::try_double_to_float(num, parsed.prefs.boost_speed);
            }
            if (menu_settings_detail::find_json_number(tuning_obj, "longarm_carry_limit", num)) {
                (void)menu_settings_detail::try_double_to_int(num, parsed.prefs.longarm_carry_limit);
            }
            if (menu_settings_detail::find_json_number(tuning_obj, "noclip_speed", num)) {
                (void)menu_settings_detail::try_double_to_float(num, parsed.prefs.noclip_speed);
            }
            if (menu_settings_detail::find_json_number(tuning_obj, "freecam_speed", num)) {
                (void)menu_settings_detail::try_double_to_float(num, parsed.prefs.freecam_speed);
            }
            if (menu_settings_detail::find_json_bool(tuning_obj, "save_toggles", bval)) {
                parsed.prefs.save_toggles = bval;
            }
            if (menu_settings_detail::find_json_bool(tuning_obj, "save_protection", bval)) {
                parsed.prefs.save_protection = bval;
            }
            if (menu_settings_detail::find_json_bool(tuning_obj, "godmode", bval)) {
                parsed.prefs.godmode = bval;
            }
            if (menu_settings_detail::find_json_bool(tuning_obj, "never_wanted", bval)) {
                parsed.prefs.never_wanted = bval;
            }
            if (menu_settings_detail::find_json_bool(tuning_obj, "infinite_focus", bval)) {
                parsed.prefs.infinite_focus = bval;
            }
            if (menu_settings_detail::find_json_bool(tuning_obj, "infinite_ammo", bval)) {
                parsed.prefs.infinite_ammo = bval;
            }
            if (menu_settings_detail::find_json_bool(tuning_obj, "vehicle_godmode", bval)) {
                parsed.prefs.vehicle_godmode = bval;
            }
            if (menu_settings_detail::find_json_bool(tuning_obj, "seatbelt", bval)) {
                parsed.prefs.seatbelt = bval;
            }
            if (menu_settings_detail::find_json_bool(tuning_obj, "infinite_stamina", bval)) {
                parsed.prefs.infinite_stamina = bval;
            }
            if (menu_settings_detail::find_json_bool(tuning_obj, "infinite_breath", bval)) {
                parsed.prefs.infinite_breath = bval;
            }
            if (menu_settings_detail::find_json_bool(tuning_obj, "never_drown", bval)) {
                parsed.prefs.never_drown = bval;
            }
            if (menu_settings_detail::find_json_bool(tuning_obj, "infinite_health", bval)) {
                parsed.prefs.infinite_health = bval;
            }
            if (menu_settings_detail::find_json_bool(tuning_obj, "bulletproof", bval)) {
                parsed.prefs.bulletproof = bval;
            }
            if (menu_settings_detail::find_json_bool(tuning_obj, "fireproof", bval)) {
                parsed.prefs.fireproof = bval;
            }
            if (menu_settings_detail::find_json_bool(tuning_obj, "explosionproof", bval)) {
                parsed.prefs.explosionproof = bval;
            }
            if (menu_settings_detail::find_json_bool(tuning_obj, "meleeproof", bval)) {
                parsed.prefs.meleeproof = bval;
            }
            if (menu_settings_detail::find_json_bool(tuning_obj, "no_critical_hits", bval)) {
                parsed.prefs.no_critical_hits = bval;
            }
            if (menu_settings_detail::find_json_bool(tuning_obj, "no_ragdoll", bval)) {
                parsed.prefs.no_ragdoll = bval;
            }
            if (menu_settings_detail::find_json_bool(tuning_obj, "sprint_indoors", bval)) {
                parsed.prefs.sprint_indoors = bval;
            }
            if (menu_settings_detail::find_json_bool(tuning_obj, "no_restricted_areas", bval)) {
                parsed.prefs.no_restricted_areas = bval;
            }
            if (menu_settings_detail::find_json_number(tuning_obj, "noclip_hotkey_vk", num)) {
                (void)menu_settings_detail::try_double_to_int(num, parsed.prefs.noclip_hotkey_vk);
            }
            if (menu_settings_detail::find_json_number(tuning_obj, "freecam_hotkey_vk", num)) {
                (void)menu_settings_detail::try_double_to_int(num, parsed.prefs.freecam_hotkey_vk);
            }
            if (menu_settings_detail::find_json_number(tuning_obj, "waypoint_tp_hotkey_vk", num)) {
                (void)menu_settings_detail::try_double_to_int(num, parsed.prefs.waypoint_tp_hotkey_vk);
            }
            if (menu_settings_detail::find_json_number(tuning_obj, "heal_hotkey_vk", num)) {
                (void)menu_settings_detail::try_double_to_int(num, parsed.prefs.heal_hotkey_vk);
            }
            if (menu_settings_detail::find_json_number(tuning_obj, "firstperson_hotkey_vk", num)) {
                (void)menu_settings_detail::try_double_to_int(num, parsed.prefs.firstperson_hotkey_vk);
            }
            if (menu_settings_detail::find_json_bool(tuning_obj, "criminal_profile_lock", bval)) {
                parsed.prefs.criminal_profile_lock = bval;
            }
            if (menu_settings_detail::find_json_number(tuning_obj, "criminal_profile_lock_key", num)) {
                (void)menu_settings_detail::try_double_to_u32(num, parsed.prefs.criminal_profile_lock_key);
            }
            if (menu_settings_detail::find_json_number(tuning_obj, "criminal_profile_lock_value", num)) {
                (void)menu_settings_detail::try_double_to_float(num, parsed.prefs.criminal_profile_lock_value);
            }
            if (menu_settings_detail::find_json_number(tuning_obj, "criminal_profile_lock_condition", num)) {
                (void)menu_settings_detail::try_double_to_int(num, parsed.prefs.criminal_profile_lock_condition);
            }
            if (menu_settings_detail::find_json_number(tuning_obj, "criminal_profile_character", num)) {
                (void)menu_settings_detail::try_double_to_int(num, parsed.prefs.criminal_profile_character);
            }
        }

        std::string_view bm_arr;
        if (menu_settings_detail::find_json_array(root, "bookmarks", bm_arr)) {
            recognized = true;
            std::size_t pos = 1u;
            const std::size_t arr_end = bm_arr.size() - 1u;
            while (pos < arr_end && parsed.bookmarks.size() < kMaxBookmarks) {
                while (pos < arr_end && bm_arr[pos] != '{') {
                    ++pos;
                }
                if (pos >= arr_end) {
                    break;
                }
                const std::size_t obj_close =
                    menu_settings_detail::find_matching_delim(bm_arr, pos, '{', '}');
                if (obj_close == std::string_view::npos || obj_close >= arr_end) {
                    break;
                }
                const std::string_view bm_obj = bm_arr.substr(pos, obj_close - pos + 1u);
                pos = obj_close + 1u;

                CustomBookmark bm{};
                double x = 0.0;
                double y = 0.0;
                double z = 0.0;
                double h = 0.0;
                if (!menu_settings_detail::find_json_number(bm_obj, "x", x) ||
                    !menu_settings_detail::find_json_number(bm_obj, "y", y) ||
                    !menu_settings_detail::find_json_number(bm_obj, "z", z) ||
                    !menu_settings_detail::try_double_to_float(x, bm.x) ||
                    !menu_settings_detail::try_double_to_float(y, bm.y) ||
                    !menu_settings_detail::try_double_to_float(z, bm.z)) {
                    continue;
                }
                bm.x = std::clamp(bm.x, -50000.0f, 50000.0f);
                bm.y = std::clamp(bm.y, -50000.0f, 50000.0f);
                bm.z = std::clamp(bm.z, -50000.0f, 50000.0f);
                if (menu_settings_detail::find_json_number(bm_obj, "heading_rad", h) ||
                    menu_settings_detail::find_json_number(bm_obj, "heading", h)) {
                    (void)menu_settings_detail::try_double_to_float(h, bm.heading_rad);
                }
                bm.heading_rad = normalize_heading_rad(bm.heading_rad);
                (void)menu_settings_detail::find_json_string(bm_obj, "name", bm.name);
                bm.name = menu_settings_detail::sanitize_bookmark_name(bm.name);
                if (bm.name.empty()) {
                    bm.name = std::string(classify_leonida_region(bm.x, bm.y)) + " #" +
                              std::to_string(parsed.bookmarks.size() + 1u);
                }
                parsed.bookmarks.push_back(std::move(bm));
            }
        }

        std::string_view rkb_obj;
        if (menu_settings_detail::find_json_object(root, "row_key_bindings", rkb_obj)) {
            recognized = true;
            parsed.row_bindings = parse_row_key_bindings_json(rkb_obj);
        }
        std::string_view startup_arr;
        if (menu_settings_detail::find_json_array(root, "startup_toggles", startup_arr)) {
            recognized = true;
            parsed.startup_toggles = parse_startup_toggles_json(startup_arr);
        }

        if (!recognized) {
            return false;
        }

        parsed.ui = sanitize_menu_settings(parsed.ui);
        parsed.prefs = sanitize_trainer_prefs(parsed.prefs);
        out = std::move(parsed);
        return true;
    }

    // Loads profile from `file_path_`. On missing, corrupt, truncated, oversized, or unsafe file,
    // gracefully falls back to clean defaults and returns false.
    bool load() {
        menu_settings_detail::retarget_settings_filename_case(file_path_);
        if (!menu_settings_detail::is_safe_settings_path(file_path_)) {
            data_ = MenuProfileData{};
            return false;
        }
        std::error_code ec;
        if (!std::filesystem::exists(file_path_, ec) || ec) {
            data_ = MenuProfileData{};
            return false;
        }
        const auto sz = std::filesystem::file_size(file_path_, ec);
        if (ec || sz == 0u || sz > kMaxSettingsFileBytes) {
            data_ = MenuProfileData{};
            return false;
        }

        std::ifstream ifs(file_path_, std::ios::binary);
        if (!ifs) {
            data_ = MenuProfileData{};
            return false;
        }
        std::ostringstream ss;
        ss << ifs.rdbuf();
        const std::string content = ss.str();

        MenuProfileData parsed{};
        if (!parse_json(content, parsed)) {
            data_ = MenuProfileData{};
            return false;
        }
        data_ = std::move(parsed);
        return true;
    }

    // Atomically persists the full profile (`<path>.tmp` then rename) to `file_path_`.
    [[nodiscard]] bool save() const {
        return menu_settings_detail::atomic_write_text_file(file_path_, serialize_json());
    }

private:
    [[nodiscard]] static float normalize_heading_rad(float rad) noexcept {
        if (!std::isfinite(rad)) {
            return 0.0f;
        }
        constexpr float kTwoPi = 6.28318530717958647692f;
        float wrapped = std::fmod(rad, kTwoPi);
        if (!std::isfinite(wrapped) || wrapped == -0.0f) {
            return 0.0f;
        }
        return wrapped;
    }

    std::filesystem::path file_path_;
    MenuProfileData data_{};
};

} // namespace vise_menu
