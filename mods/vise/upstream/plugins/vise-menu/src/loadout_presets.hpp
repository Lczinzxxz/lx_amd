#pragma once

#include "menu_settings.hpp"

#include <algorithm>
#include <cctype>
#include <cmath>
#include <cstddef>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <filesystem>
#include <fstream>
#include <optional>
#include <sstream>
#include <string>
#include <string_view>
#include <system_error>
#include <utility>
#include <vector>

namespace vise_menu {

inline constexpr std::size_t kMaxLoadoutPresets = 32u;
inline constexpr std::uintmax_t kMaxLoadoutFileBytes = 512u * 1024u;
inline constexpr std::wstring_view kLoadoutFileName = L"loadouts.json";

struct LoadoutPreset {
    std::string name;

    // Vehicle state
    std::string vehicle_model;
    std::string vehicle_display_name;
    uint32_t paint_primary_mod_hash = 0u;
    uint32_t paint_secondary_mod_hash = 0u;
    std::string paint_preset_name;
    std::string plate_text;
    bool vehicle_god_mode = false;
    bool bulletproof_tyres = false;
    bool infinite_nitrous = false;

    // Player & weapon state
    bool god_mode = false;
    bool never_wanted = false;
    bool super_jump = false;
    bool infinite_ammo = false;
    bool no_reload = false;
    float fast_run_mult = 1.0f;
    uint32_t primary_weapon_hash = 0u;

    // Saved world position
    bool has_position = false;
    float pos_x = 0.0f;
    float pos_y = 0.0f;
    float pos_z = 0.0f;
    float heading_rad = 0.0f;
};

namespace loadout_detail {

[[nodiscard]] inline std::string sanitize_name(std::string_view raw, std::size_t max_len = 64u) {
    std::string out;
    out.reserve(std::min<std::size_t>(raw.size(), max_len));
    for (char c : raw) {
        const auto uc = static_cast<unsigned char>(c);
        if (uc < 0x20u || uc == 0x7Fu) {
            continue;
        }
        out.push_back(c);
        if (out.size() >= max_len) {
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

[[nodiscard]] inline std::string to_lower_ascii(std::string_view s) {
    std::string out;
    out.reserve(s.size());
    for (char c : s) {
        out.push_back(static_cast<char>(std::tolower(static_cast<unsigned char>(c))));
    }
    return out;
}

[[nodiscard]] inline std::string sanitize_plate(std::string_view raw) {
    std::string out;
    out.reserve(8u);
    for (char c : raw) {
        auto uc = static_cast<unsigned char>(c);
        if (uc >= 'a' && uc <= 'z') {
            uc = static_cast<unsigned char>(uc - ('a' - 'A'));
        }
        if ((uc >= 'A' && uc <= 'Z') || (uc >= '0' && uc <= '9') || uc == ' ') {
            if (uc == ' ' && out.empty()) {
                continue;
            }
            out.push_back(static_cast<char>(uc));
            if (out.size() >= 8u) {
                break;
            }
        }
    }
    while (!out.empty() && out.back() == ' ') {
        out.pop_back();
    }
    return out;
}

} // namespace loadout_detail

[[nodiscard]] inline LoadoutPreset sanitize_loadout_preset(LoadoutPreset p) {
    p.name = loadout_detail::sanitize_name(p.name, 64u);
    p.vehicle_model = loadout_detail::to_lower_ascii(loadout_detail::sanitize_name(p.vehicle_model, 64u));
    p.vehicle_display_name = loadout_detail::sanitize_name(p.vehicle_display_name, 64u);
    if (p.vehicle_display_name.empty() && !p.vehicle_model.empty()) {
        p.vehicle_display_name = p.vehicle_model;
    }
    p.paint_preset_name = loadout_detail::sanitize_name(p.paint_preset_name, 48u);
    p.plate_text = loadout_detail::sanitize_plate(p.plate_text);
    p.fast_run_mult = std::isfinite(p.fast_run_mult)
        ? std::clamp(p.fast_run_mult, 1.0f, 3.0f)
        : 1.0f;
    if (!std::isfinite(p.pos_x) || !std::isfinite(p.pos_y) || !std::isfinite(p.pos_z)) {
        p.has_position = false;
        p.pos_x = 0.0f;
        p.pos_y = 0.0f;
        p.pos_z = 0.0f;
        p.heading_rad = 0.0f;
    } else {
        p.pos_x = std::clamp(p.pos_x, -50000.0f, 50000.0f);
        p.pos_y = std::clamp(p.pos_y, -50000.0f, 50000.0f);
        p.pos_z = std::clamp(p.pos_z, -50000.0f, 50000.0f);
        if (!std::isfinite(p.heading_rad)) {
            p.heading_rad = 0.0f;
        } else {
            constexpr float kTwoPi = 6.28318530717958647692f;
            float wrapped = std::fmod(p.heading_rad, kTwoPi);
            p.heading_rad = (!std::isfinite(wrapped) || wrapped == -0.0f) ? 0.0f : wrapped;
        }
    }
    return p;
}

// Persistent JSON-backed Loadout Presets store (%LOCALAPPDATA%\VISE\loadouts.json).
class LoadoutPresetStore {
public:
    static constexpr std::size_t kMaxPresets = kMaxLoadoutPresets;

    [[nodiscard]] const std::vector<LoadoutPreset>& presets() const noexcept {
        return presets_;
    }

    [[nodiscard]] bool empty() const noexcept {
        return presets_.empty();
    }

    [[nodiscard]] std::size_t size() const noexcept {
        return presets_.size();
    }

    void clear() noexcept {
        presets_.clear();
    }

    [[nodiscard]] std::string make_auto_name(std::string_view hint = {}) const {
        const std::string clean_hint = loadout_detail::sanitize_name(hint, 32u);
        const std::string prefix = clean_hint.empty() ? std::string("Loadout") : clean_hint;
        std::size_t idx = presets_.size() + 1u;
        for (std::size_t attempt = 0u; attempt < kMaxPresets + 16u; ++attempt) {
            const std::string candidate = prefix + " #" + std::to_string(idx);
            if (!find_by_name(candidate).has_value()) {
                return candidate;
            }
            ++idx;
        }
        return prefix + " #" + std::to_string(idx);
    }

    [[nodiscard]] std::optional<LoadoutPreset> find_by_name(std::string_view name) const {
        const std::string key = loadout_detail::to_lower_ascii(loadout_detail::sanitize_name(name, 64u));
        if (key.empty()) {
            return std::nullopt;
        }
        for (const auto& p : presets_) {
            if (loadout_detail::to_lower_ascii(p.name) == key) {
                return p;
            }
        }
        return std::nullopt;
    }

    // Inserts or updates a preset by case-insensitive name. Returns the stored preset.
    LoadoutPreset upsert(LoadoutPreset preset) {
        preset = sanitize_loadout_preset(std::move(preset));
        if (preset.name.empty()) {
            preset.name = make_auto_name(preset.vehicle_display_name);
        }
        const std::string key = loadout_detail::to_lower_ascii(preset.name);
        for (auto& existing : presets_) {
            if (loadout_detail::to_lower_ascii(existing.name) == key) {
                existing = preset;
                return existing;
            }
        }
        if (presets_.size() >= kMaxPresets) {
            presets_.erase(presets_.begin());
        }
        presets_.push_back(preset);
        return presets_.back();
    }

    bool remove_by_index(std::size_t index, std::string* out_name = nullptr) {
        if (index >= presets_.size()) {
            return false;
        }
        if (out_name != nullptr) {
            *out_name = presets_[index].name;
        }
        presets_.erase(presets_.begin() + static_cast<std::ptrdiff_t>(index));
        return true;
    }

    bool remove_by_name(std::string_view name) {
        const std::string key = loadout_detail::to_lower_ascii(loadout_detail::sanitize_name(name, 64u));
        if (key.empty()) {
            return false;
        }
        for (std::size_t i = 0u; i < presets_.size(); ++i) {
            if (loadout_detail::to_lower_ascii(presets_[i].name) == key) {
                presets_.erase(presets_.begin() + static_cast<std::ptrdiff_t>(i));
                return true;
            }
        }
        return false;
    }

    [[nodiscard]] std::string serialize_json() const {
        std::ostringstream os;
        os << "{\n"
           << "  \"version\": 1,\n"
           << "  \"loadouts\": [\n";

        const std::size_t count = std::min<std::size_t>(presets_.size(), kMaxPresets);
        for (std::size_t i = 0u; i < count; ++i) {
            const LoadoutPreset p = sanitize_loadout_preset(presets_[i]);
            char num_buf[512]{};
            std::snprintf(num_buf, sizeof(num_buf),
                          "\"paint_primary_mod_hash\": %u, "
                          "\"paint_secondary_mod_hash\": %u, "
                          "\"fast_run_mult\": %.2f, "
                          "\"primary_weapon_hash\": %u, "
                          "\"has_position\": %s, "
                          "\"pos_x\": %.3f, \"pos_y\": %.3f, \"pos_z\": %.3f, \"heading_rad\": %.4f",
                          static_cast<unsigned>(p.paint_primary_mod_hash),
                          static_cast<unsigned>(p.paint_secondary_mod_hash),
                          static_cast<double>(p.fast_run_mult),
                          static_cast<unsigned>(p.primary_weapon_hash),
                          p.has_position ? "true" : "false",
                          static_cast<double>(p.pos_x),
                          static_cast<double>(p.pos_y),
                          static_cast<double>(p.pos_z),
                          static_cast<double>(p.heading_rad));

            os << "    {"
               << "\"name\": \"" << menu_settings_detail::escape_json(p.name) << "\", "
               << "\"vehicle_model\": \"" << menu_settings_detail::escape_json(p.vehicle_model) << "\", "
               << "\"vehicle_display_name\": \"" << menu_settings_detail::escape_json(p.vehicle_display_name) << "\", "
               << "\"paint_preset_name\": \"" << menu_settings_detail::escape_json(p.paint_preset_name) << "\", "
               << "\"plate_text\": \"" << menu_settings_detail::escape_json(p.plate_text) << "\", "
               << "\"vehicle_god_mode\": " << (p.vehicle_god_mode ? "true" : "false") << ", "
               << "\"bulletproof_tyres\": " << (p.bulletproof_tyres ? "true" : "false") << ", "
               << "\"infinite_nitrous\": " << (p.infinite_nitrous ? "true" : "false") << ", "
               << "\"god_mode\": " << (p.god_mode ? "true" : "false") << ", "
               << "\"never_wanted\": " << (p.never_wanted ? "true" : "false") << ", "
               << "\"super_jump\": " << (p.super_jump ? "true" : "false") << ", "
               << "\"infinite_ammo\": " << (p.infinite_ammo ? "true" : "false") << ", "
               << "\"no_reload\": " << (p.no_reload ? "true" : "false") << ", "
               << num_buf
               << "}";
            if (i + 1u < count) {
                os << ",";
            }
            os << "\n";
        }
        os << "  ]\n}\n";
        return os.str();
    }

    bool parse_json(std::string_view raw) {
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

        std::string_view arr;
        if (!menu_settings_detail::find_json_array(root, "loadouts", arr)) {
            return false;
        }

        std::vector<LoadoutPreset> parsed;
        std::size_t pos = 1u;
        const std::size_t arr_end = arr.size() - 1u;
        while (pos < arr_end && parsed.size() < kMaxPresets) {
            while (pos < arr_end && (std::isspace(static_cast<unsigned char>(arr[pos])) || arr[pos] == ',')) {
                ++pos;
            }
            if (pos >= arr_end || arr[pos] != '{') {
                break;
            }
            const std::size_t obj_close = menu_settings_detail::find_matching_delim(arr, pos, '{', '}');
            if (obj_close == std::string_view::npos || obj_close > arr_end) {
                break;
            }
            const std::string_view obj = arr.substr(pos, obj_close - pos + 1u);
            pos = obj_close + 1u;

            LoadoutPreset p{};
            (void)menu_settings_detail::find_json_string(obj, "name", p.name);
            (void)menu_settings_detail::find_json_string(obj, "vehicle_model", p.vehicle_model);
            (void)menu_settings_detail::find_json_string(obj, "vehicle_display_name", p.vehicle_display_name);
            (void)menu_settings_detail::find_json_string(obj, "paint_preset_name", p.paint_preset_name);
            (void)menu_settings_detail::find_json_string(obj, "plate_text", p.plate_text);

            (void)menu_settings_detail::find_json_bool(obj, "vehicle_god_mode", p.vehicle_god_mode);
            (void)menu_settings_detail::find_json_bool(obj, "bulletproof_tyres", p.bulletproof_tyres);
            (void)menu_settings_detail::find_json_bool(obj, "infinite_nitrous", p.infinite_nitrous);
            (void)menu_settings_detail::find_json_bool(obj, "god_mode", p.god_mode);
            (void)menu_settings_detail::find_json_bool(obj, "never_wanted", p.never_wanted);
            (void)menu_settings_detail::find_json_bool(obj, "super_jump", p.super_jump);
            (void)menu_settings_detail::find_json_bool(obj, "infinite_ammo", p.infinite_ammo);
            (void)menu_settings_detail::find_json_bool(obj, "no_reload", p.no_reload);
            (void)menu_settings_detail::find_json_bool(obj, "has_position", p.has_position);

            double dval = 0.0;
            if (menu_settings_detail::find_json_number(obj, "paint_primary_mod_hash", dval)) {
                (void)menu_settings_detail::try_double_to_u32(dval, p.paint_primary_mod_hash);
            }
            if (menu_settings_detail::find_json_number(obj, "paint_secondary_mod_hash", dval)) {
                (void)menu_settings_detail::try_double_to_u32(dval, p.paint_secondary_mod_hash);
            }
            if (menu_settings_detail::find_json_number(obj, "fast_run_mult", dval)) {
                (void)menu_settings_detail::try_double_to_float(dval, p.fast_run_mult);
            }
            if (menu_settings_detail::find_json_number(obj, "primary_weapon_hash", dval)) {
                (void)menu_settings_detail::try_double_to_u32(dval, p.primary_weapon_hash);
            }
            bool valid_pos = true;
            if (menu_settings_detail::find_json_number(obj, "pos_x", dval) &&
                !menu_settings_detail::try_double_to_float(dval, p.pos_x)) {
                valid_pos = false;
            }
            if (menu_settings_detail::find_json_number(obj, "pos_y", dval) &&
                !menu_settings_detail::try_double_to_float(dval, p.pos_y)) {
                valid_pos = false;
            }
            if (menu_settings_detail::find_json_number(obj, "pos_z", dval) &&
                !menu_settings_detail::try_double_to_float(dval, p.pos_z)) {
                valid_pos = false;
            }
            if (!valid_pos) {
                p.has_position = false;
                p.pos_x = 0.0f;
                p.pos_y = 0.0f;
                p.pos_z = 0.0f;
                p.heading_rad = 0.0f;
            } else if (menu_settings_detail::find_json_number(obj, "heading_rad", dval)) {
                (void)menu_settings_detail::try_double_to_float(dval, p.heading_rad);
            }

            p = sanitize_loadout_preset(std::move(p));
            if (p.name.empty()) {
                continue;
            }
            // Deduplicate by case-insensitive name (later entry wins).
            const std::string key = loadout_detail::to_lower_ascii(p.name);
            bool replaced = false;
            for (auto& ex : parsed) {
                if (loadout_detail::to_lower_ascii(ex.name) == key) {
                    ex = p;
                    replaced = true;
                    break;
                }
            }
            if (!replaced) {
                parsed.push_back(std::move(p));
            }
        }

        presets_ = std::move(parsed);
        return true;
    }

    bool load_from_file(const std::filesystem::path& path) {
        if (!menu_settings_detail::is_safe_settings_path(path)) {
            return false;
        }
        std::error_code ec;
        if (!std::filesystem::exists(path, ec)) {
            return false;
        }
        const auto sz = std::filesystem::file_size(path, ec);
        if (ec || sz > kMaxLoadoutFileBytes) {
            return false;
        }
        std::ifstream ifs(path, std::ios::binary);
        if (!ifs) {
            return false;
        }
        std::ostringstream ss;
        ss << ifs.rdbuf();
        return parse_json(ss.str());
    }

    bool save_to_file(const std::filesystem::path& path) const {
        return menu_settings_detail::atomic_write_text_file(path, serialize_json());
    }

private:
    std::vector<LoadoutPreset> presets_;
};

} // namespace vise_menu
