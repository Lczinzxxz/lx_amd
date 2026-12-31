#pragma once

#include "menu_settings.hpp"

#include <algorithm>
#include <array>
#include <cctype>
#include <cmath>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <filesystem>
#include <fstream>
#include <optional>
#include <sstream>
#include <string>
#include <string_view>
#include <vector>

namespace vise_menu {

struct RecentVehicleEntry {
    std::string model;
    std::string display_name;
    uint32_t factory_preset = 0u;

    [[nodiscard]] bool matches(std::string_view key, uint32_t preset) const noexcept {
        return model == key && factory_preset == preset;
    }
};

struct VehiclePreset {
    std::string name;
    std::string model;
    std::string display_name;
    bool god_mode = false;
    bool bulletproof_tyres = false;
    bool nitrous = false;
    float top_speed_mult = 1.0f;
    int lights_mode = 0; // 0=Auto, 1=Off, 2=On, 3=High Beams
    bool clean = true;
};

struct VehicleSearchFilter {
    int letter_index = 0; // 0=All, 1..26='A'..'Z', 27='0-9'
    int brand_index = 0;  // 0=All, 1..N brands
    int domain_index = 0; // 0=All, 1=Favorites, 2=Street/Sport, 3=Off-Road/SUV, 4=Air, 5=Water, 6=Heavy/Utility, 7=Emergency/Mil

    void reset() noexcept {
        letter_index = 0;
        brand_index = 0;
        domain_index = 0;
    }

    [[nodiscard]] bool is_default() const noexcept {
        return letter_index == 0 && brand_index == 0 && domain_index == 0;
    }
};

inline constexpr std::array<const char*, 28> kVehicleLetterChoices = {{
    "All",
    "A", "B", "C", "D", "E", "F", "G", "H", "I", "J", "K", "L", "M",
    "N", "O", "P", "Q", "R", "S", "T", "U", "V", "W", "X", "Y", "Z",
    "0-9",
}};

inline constexpr std::array<const char*, 24> kVehicleBrandChoices = {{
    "All Makes",
    "Bravado",
    "Vapid",
    "Declasse",
    "Grotti",
    "Pegassi",
    "Pfister",
    "Karin",
    "HVY",
    "Hauners",
    "Bottcher",
    "Maibatsu",
    "Buckingham",
    "Whiffler",
    "Albany",
    "Benefactor",
    "Brute",
    "Calder",
    "Dinka",
    "Interstate",
    "Nagasaki",
    "Rugger",
    "Ubermacht",
    "Western",
}};

inline constexpr std::array<const char*, 8> kVehicleDomainChoices = {{
    "All Types",
    "Favorites Only",
    "Street & Sport",
    "Off-Road & SUV",
    "Air (Planes & Helis)",
    "Water (Boats)",
    "Utility & Trains",
    "Emergency & Military",
}};

namespace detail {

[[nodiscard]] inline std::string sanitize_text(std::string_view s, std::size_t max_len = 80u) {
    std::string out;
    out.reserve(std::min<std::size_t>(s.size(), max_len));
    for (char c : s) {
        const auto uc = static_cast<unsigned char>(c);
        if (uc < 0x20u || uc == 0x7Fu) {
            continue;
        }
        out.push_back(c);
        if (out.size() >= max_len) {
            break;
        }
    }
    size_t start = 0;
    while (start < out.size() && std::isspace(static_cast<unsigned char>(out[start]))) {
        ++start;
    }
    size_t end = out.size();
    while (end > start && std::isspace(static_cast<unsigned char>(out[end - 1]))) {
        --end;
    }
    return out.substr(start, end - start);
}

[[nodiscard]] inline std::string to_lower_trimmed(std::string_view s) {
    std::string out = sanitize_text(s);
    for (char& c : out) {
        c = static_cast<char>(std::tolower(static_cast<unsigned char>(c)));
    }
    return out;
}

[[nodiscard]] inline bool contains_icase(std::string_view haystack, std::string_view needle) noexcept {
    if (needle.empty()) {
        return true;
    }
    if (needle.size() > haystack.size()) {
        return false;
    }
    for (size_t i = 0; i + needle.size() <= haystack.size(); ++i) {
        bool match = true;
        for (size_t j = 0; j < needle.size(); ++j) {
            const auto a = static_cast<unsigned char>(haystack[i + j]);
            const auto b = static_cast<unsigned char>(needle[j]);
            if (std::tolower(a) != std::tolower(b)) {
                match = false;
                break;
            }
        }
        if (match) {
            return true;
        }
    }
    return false;
}

[[nodiscard]] inline std::string escape_json_str(std::string_view s) {
    std::string out;
    out.reserve(s.size() + 8);
    for (char c : s) {
        switch (c) {
            case '\"': out += "\\\""; break;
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

[[nodiscard]] inline bool parse_quoted_at(std::string_view text, size_t& pos, std::string& out) {
    return menu_settings_detail::parse_quoted_string(text, pos, out);
}

[[nodiscard]] inline bool find_json_string(std::string_view obj, std::string_view key, std::string& out) {
    return menu_settings_detail::find_json_string(obj, key, out);
}

[[nodiscard]] inline bool find_json_number(std::string_view obj, std::string_view key, double& out) {
    return menu_settings_detail::find_json_number(obj, key, out);
}

[[nodiscard]] inline bool find_json_bool(std::string_view obj, std::string_view key, bool& out) {
    return menu_settings_detail::find_json_bool(obj, key, out);
}

[[nodiscard]] inline char first_alnum_upper(std::string_view s) noexcept {
    for (char c : s) {
        const auto uc = static_cast<unsigned char>(c);
        if (std::isalnum(uc)) {
            return static_cast<char>(std::toupper(uc));
        }
    }
    return '\0';
}

} // namespace detail

[[nodiscard]] inline VehiclePreset sanitize_vehicle_preset(VehiclePreset p) {
    p.model = detail::to_lower_trimmed(p.model);
    p.display_name = detail::sanitize_text(p.display_name);
    p.name = detail::sanitize_text(p.name);
    if (p.display_name.empty()) {
        p.display_name = p.model;
    }
    if (p.name.empty()) {
        p.name = p.display_name;
    }
    p.top_speed_mult = std::isfinite(p.top_speed_mult)
        ? std::clamp(p.top_speed_mult, 1.0f, 5.0f)
        : 1.0f;
    p.lights_mode = std::clamp(p.lights_mode, 0, 3);
    return p;
}

[[nodiscard]] inline bool vehicle_matches_filter(std::string_view model,
                                                 std::string_view display,
                                                 std::string_view category,
                                                 bool is_favorite,
                                                 const VehicleSearchFilter& filter) noexcept {
    // 1. Domain / Type filter
    switch (filter.domain_index) {
        case 1: // Favorites Only
            if (!is_favorite) return false;
            break;
        case 2: // Street & Sport
            if (category != "veh_cat_super" &&
                category != "veh_cat_sports" &&
                category != "veh_cat_sports_classics" &&
                category != "veh_cat_muscle" &&
                category != "veh_cat_coupes_sedans" &&
                category != "veh_cat_coupes" &&
                category != "veh_cat_sedans" &&
                category != "veh_cat_compacts" &&
                category != "veh_cat_motorcycles" &&
                category != "veh_cat_bicycles") {
                return false;
            }
            break;
        case 3: // Off-Road & SUV
            if (category != "veh_cat_offroad" &&
                category != "veh_cat_suvs" &&
                category != "veh_cat_pickups" &&
                category != "veh_cat_vans") {
                return false;
            }
            break;
        case 4: // Air
            if (category != "veh_cat_planes" && category != "veh_cat_helicopters") {
                return false;
            }
            break;
        case 5: // Water
            if (category != "veh_cat_boats") {
                return false;
            }
            break;
        case 6: // Utility & Trains
            if (category != "veh_cat_utility" &&
                category != "veh_cat_commercial" &&
                category != "veh_cat_industrial" &&
                category != "veh_cat_service" &&
                category != "veh_cat_trailers" &&
                category != "veh_cat_trains" &&
                category != "veh_cat_variants") {
                return false;
            }
            break;
        case 7: // Emergency & Military
            if (category != "veh_cat_emergency" && category != "veh_cat_military") {
                return false;
            }
            break;
        case 0:
        default:
            break;
    }

    // 2. Brand / Make filter
    if (filter.brand_index > 0 &&
        filter.brand_index < static_cast<int>(kVehicleBrandChoices.size())) {
        const std::string_view brand = kVehicleBrandChoices[static_cast<size_t>(filter.brand_index)];
        if (!detail::contains_icase(display, brand) && !detail::contains_icase(model, brand)) {
            return false;
        }
    }

    // 3. First Letter filter (matches first alphanumeric char of model or display name)
    if (filter.letter_index > 0 &&
        filter.letter_index < static_cast<int>(kVehicleLetterChoices.size())) {
        const char m_ch = detail::first_alnum_upper(model);
        const char d_ch = detail::first_alnum_upper(display);
        if (filter.letter_index == 27) {
            const bool m_digit = (m_ch >= '0' && m_ch <= '9');
            const bool d_digit = (d_ch >= '0' && d_ch <= '9');
            if (!m_digit && !d_digit) {
                return false;
            }
        } else {
            const char target = static_cast<char>('A' + (filter.letter_index - 1));
            // Also check the word after leading year like "'95 Grotti Cheetah" -> 'G' or 'C'
            bool word_hit = (m_ch == target) || (d_ch == target);
            if (!word_hit) {
                bool at_word_start = true;
                for (char c : display) {
                    const auto uc = static_cast<unsigned char>(c);
                    if (std::isspace(uc) || c == '\'' || c == '-' || c == '(') {
                        at_word_start = true;
                    } else if (at_word_start) {
                        if (std::isalpha(uc) && static_cast<char>(std::toupper(uc)) == target) {
                            word_hit = true;
                            break;
                        }
                        at_word_start = false;
                    }
                }
            }
            if (!word_hit) {
                return false;
            }
        }
    }

    return true;
}

// Persistent store for starred favorite vehicles and custom vehicle presets
// (%LOCALAPPDATA%\VISE\favorites.json).
class VehicleFavoritesStore {
public:
    static constexpr size_t kMaxFavorites    = 64u;
    static constexpr size_t kMaxPresets      = 32u;
    static constexpr size_t kMaxRecentSpawns = 10u;

    [[nodiscard]] bool is_favorite(std::string_view model) const {
        const std::string key = detail::to_lower_trimmed(model);
        if (key.empty()) {
            return false;
        }
        return std::find(favorites_.begin(), favorites_.end(), key) != favorites_.end();
    }

    // Returns true if model is now starred, false if unstarred or invalid.
    bool toggle_favorite(std::string_view model) {
        const std::string key = detail::to_lower_trimmed(model);
        if (key.empty()) {
            return false;
        }
        if (std::erase(favorites_, key) != 0u) {
            return false;
        }
        if (favorites_.size() >= kMaxFavorites) {
            favorites_.erase(favorites_.begin());
        }
        favorites_.push_back(key);
        return true;
    }

    void clear_favorites() noexcept {
        favorites_.clear();
    }

    [[nodiscard]] const std::vector<std::string>& favorites() const noexcept {
        return favorites_;
    }

    [[nodiscard]] std::optional<std::string> top_favorite() const {
        if (favorites_.empty()) {
            return std::nullopt;
        }
        return favorites_.front();
    }

    // Records a recently spawned vehicle at the front (most recent first),
    // deduplicating by normalized model and factory preset, capped at kMaxRecentSpawns.
    void record_recent_spawn(std::string_view model, std::string_view display_name = {},
                             uint32_t factory_preset = 0u) {
        const std::string key = detail::to_lower_trimmed(model);
        if (key.empty()) {
            return;
        }
        std::string label = detail::sanitize_text(display_name);
        if (label.empty()) {
            label = key;
        }
        const auto it = std::find_if(recent_spawns_.begin(), recent_spawns_.end(),
                                     [&](const RecentVehicleEntry& e) { return e.matches(key, factory_preset); });
        if (it != recent_spawns_.end()) {
            recent_spawns_.erase(it);
        }
        recent_spawns_.insert(recent_spawns_.begin(), RecentVehicleEntry{key, std::move(label), factory_preset});
        if (recent_spawns_.size() > kMaxRecentSpawns) {
            recent_spawns_.resize(kMaxRecentSpawns);
        }
    }

    void clear_recent_spawns() noexcept {
        recent_spawns_.clear();
    }

    [[nodiscard]] const std::vector<RecentVehicleEntry>& recent_spawns() const noexcept {
        return recent_spawns_;
    }

    void add_preset(VehiclePreset preset) {
        preset = sanitize_vehicle_preset(std::move(preset));
        if (preset.model.empty()) {
            return;
        }
        const std::string key_name = detail::to_lower_trimmed(preset.name);
        for (auto& existing : presets_) {
            if (detail::to_lower_trimmed(existing.name) == key_name) {
                existing = std::move(preset);
                return;
            }
        }
        if (presets_.size() >= kMaxPresets) {
            presets_.erase(presets_.begin());
        }
        presets_.push_back(std::move(preset));
    }

    bool remove_last_preset(std::string* out_name = nullptr) {
        if (presets_.empty()) {
            return false;
        }
        if (out_name) {
            *out_name = presets_.back().name;
        }
        presets_.pop_back();
        return true;
    }

    void clear_presets() noexcept {
        presets_.clear();
    }

    [[nodiscard]] const std::vector<VehiclePreset>& presets() const noexcept {
        return presets_;
    }

    [[nodiscard]] std::string serialize_json() const {
        std::ostringstream os;
        os << "{\n  \"favorites\": [";
        for (size_t i = 0; i < favorites_.size(); ++i) {
            if (i > 0) os << ", ";
            os << "\"" << detail::escape_json_str(favorites_[i]) << "\"";
        }
        os << "],\n  \"presets\": [\n";
        for (size_t i = 0; i < presets_.size(); ++i) {
            const auto& pr = presets_[i];
            char speed_buf[32]{};
            std::snprintf(speed_buf, sizeof(speed_buf), "%.2f", static_cast<double>(pr.top_speed_mult));
            os << "    {"
               << "\"name\": \"" << detail::escape_json_str(pr.name) << "\", "
               << "\"model\": \"" << detail::escape_json_str(pr.model) << "\", "
               << "\"display_name\": \"" << detail::escape_json_str(pr.display_name) << "\", "
               << "\"god_mode\": " << (pr.god_mode ? "true" : "false") << ", "
               << "\"bulletproof_tyres\": " << (pr.bulletproof_tyres ? "true" : "false") << ", "
               << "\"nitrous\": " << (pr.nitrous ? "true" : "false") << ", "
               << "\"top_speed_mult\": " << speed_buf << ", "
               << "\"lights_mode\": " << pr.lights_mode << ", "
               << "\"clean\": " << (pr.clean ? "true" : "false")
               << "}";
            if (i + 1 < presets_.size()) {
                os << ",";
            }
            os << "\n";
        }
        os << "  ],\n  \"recent\": [\n";
        for (size_t i = 0; i < recent_spawns_.size(); ++i) {
            const auto& r = recent_spawns_[i];
            os << "    {"
               << "\"model\": \"" << detail::escape_json_str(r.model) << "\", "
               << "\"display_name\": \"" << detail::escape_json_str(r.display_name) << "\"";
            if (r.factory_preset != 0u) {
                os << ", \"factory_preset\": " << r.factory_preset;
            }
            os << "}";
            if (i + 1 < recent_spawns_.size()) {
                os << ",";
            }
            os << "\n";
        }
        os << "  ]\n}\n";
        return os.str();
    }

    bool parse_json(std::string_view text) {
        std::size_t start = 0u;
        while (start < text.size() && std::isspace(static_cast<unsigned char>(text[start]))) {
            ++start;
        }
        if (start >= text.size() || text[start] != '{') {
            return false;
        }
        const std::size_t close = menu_settings_detail::find_matching_delim(text, start, '{', '}');
        if (close == std::string_view::npos) {
            return false;
        }
        const std::string_view root = text.substr(start, close - start + 1u);

        std::vector<std::string> parsed_favs;
        std::vector<VehiclePreset> parsed_presets;
        std::vector<RecentVehicleEntry> parsed_recent;

        // Parse "favorites": [ ... ]
        std::string_view fav_arr;
        const bool has_favs = menu_settings_detail::find_json_array(root, "favorites", fav_arr);
        if (has_favs && fav_arr.size() >= 2u) {
            std::size_t pos = 1u;
            const std::size_t end = fav_arr.size() - 1u;
            while (pos < end && parsed_favs.size() < kMaxFavorites) {
                while (pos < end &&
                       (std::isspace(static_cast<unsigned char>(fav_arr[pos])) || fav_arr[pos] == ',')) {
                    ++pos;
                }
                if (pos >= end) {
                    break;
                }
                std::string item;
                if (!detail::parse_quoted_at(fav_arr, pos, item)) {
                    break;
                }
                const std::string key = detail::to_lower_trimmed(item);
                if (!key.empty() &&
                    std::find(parsed_favs.begin(), parsed_favs.end(), key) == parsed_favs.end()) {
                    parsed_favs.push_back(key);
                }
            }
        }

        // Parse "presets": [ { ... }, ... ]
        std::string_view pre_arr;
        const bool has_presets = menu_settings_detail::find_json_array(root, "presets", pre_arr);
        if (has_presets && pre_arr.size() >= 2u) {
            std::size_t pos = 1u;
            const std::size_t end = pre_arr.size() - 1u;
            while (pos < end && parsed_presets.size() < kMaxPresets) {
                while (pos < end &&
                       (std::isspace(static_cast<unsigned char>(pre_arr[pos])) || pre_arr[pos] == ',')) {
                    ++pos;
                }
                if (pos >= end || pre_arr[pos] != '{') {
                    break;
                }
                const std::size_t obj_close = menu_settings_detail::find_matching_delim(pre_arr, pos, '{', '}');
                if (obj_close == std::string_view::npos || obj_close > end) {
                    break;
                }
                const std::string_view obj = pre_arr.substr(pos, obj_close - pos + 1u);
                pos = obj_close + 1u;

                VehiclePreset pr{};
                if (!detail::find_json_string(obj, "model", pr.model)) {
                    continue;
                }
                (void)detail::find_json_string(obj, "name", pr.name);
                (void)detail::find_json_string(obj, "display_name", pr.display_name);
                (void)detail::find_json_bool(obj, "god_mode", pr.god_mode);
                (void)detail::find_json_bool(obj, "bulletproof_tyres", pr.bulletproof_tyres);
                (void)detail::find_json_bool(obj, "nitrous", pr.nitrous);
                double dval = 1.0;
                if (detail::find_json_number(obj, "top_speed_mult", dval)) {
                    (void)menu_settings_detail::try_double_to_float(dval, pr.top_speed_mult);
                }
                if (detail::find_json_number(obj, "lights_mode", dval)) {
                    (void)menu_settings_detail::try_double_to_int(dval, pr.lights_mode);
                }
                (void)detail::find_json_bool(obj, "clean", pr.clean);
                pr = sanitize_vehicle_preset(std::move(pr));
                if (!pr.model.empty()) {
                    const std::string key_name = detail::to_lower_trimmed(pr.name);
                    bool replaced = false;
                    for (auto& ex : parsed_presets) {
                        if (detail::to_lower_trimmed(ex.name) == key_name) {
                            ex = std::move(pr);
                            replaced = true;
                            break;
                        }
                    }
                    if (!replaced) {
                        parsed_presets.push_back(std::move(pr));
                    }
                }
            }
        }

        // Older recent entries omit the optional factory preset.
        std::string_view rec_arr;
        const bool has_recent = menu_settings_detail::find_json_array(root, "recent", rec_arr);
        if (has_recent && rec_arr.size() >= 2u) {
            std::size_t pos = 1u;
            const std::size_t end = rec_arr.size() - 1u;
            while (pos < end && parsed_recent.size() < kMaxRecentSpawns) {
                while (pos < end &&
                       (std::isspace(static_cast<unsigned char>(rec_arr[pos])) || rec_arr[pos] == ',')) {
                    ++pos;
                }
                if (pos >= end || rec_arr[pos] != '{') {
                    break;
                }
                const std::size_t obj_close = menu_settings_detail::find_matching_delim(rec_arr, pos, '{', '}');
                if (obj_close == std::string_view::npos || obj_close > end) {
                    break;
                }
                const std::string_view obj = rec_arr.substr(pos, obj_close - pos + 1u);
                pos = obj_close + 1u;

                RecentVehicleEntry entry{};
                if (!detail::find_json_string(obj, "model", entry.model)) {
                    continue;
                }
                entry.model = detail::to_lower_trimmed(entry.model);
                if (entry.model.empty()) {
                    continue;
                }
                (void)detail::find_json_string(obj, "display_name", entry.display_name);
                entry.display_name = detail::sanitize_text(entry.display_name);
                if (entry.display_name.empty()) {
                    entry.display_name = entry.model;
                }
                double factory_preset = 0.0;
                if (detail::find_json_number(obj, "factory_preset", factory_preset) &&
                    factory_preset > 0.0 && factory_preset <= UINT32_MAX &&
                    std::trunc(factory_preset) == factory_preset) {
                    entry.factory_preset = static_cast<uint32_t>(factory_preset);
                }
                const bool dup = std::any_of(parsed_recent.begin(), parsed_recent.end(),
                                             [&](const RecentVehicleEntry& e) {
                                                 return e.matches(entry.model, entry.factory_preset);
                                             });
                if (!dup) {
                    parsed_recent.push_back(std::move(entry));
                }
            }
        }

        if (!has_favs && !has_presets && !has_recent) {
            return false;
        }

        favorites_ = std::move(parsed_favs);
        presets_ = std::move(parsed_presets);
        if (has_recent) {
            recent_spawns_ = std::move(parsed_recent);
        }
        return true;
    }

    bool load_from_file(const std::filesystem::path& path) {
        constexpr std::uintmax_t kMaxBytes = 1024u * 1024u;
        if (!menu_settings_detail::is_safe_settings_path(path)) {
            return false;
        }
        std::error_code ec;
        if (!std::filesystem::exists(path, ec)) {
            return false;
        }
        const auto sz = std::filesystem::file_size(path, ec);
        if (ec || sz > kMaxBytes) {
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
    std::vector<std::string> favorites_;
    std::vector<VehiclePreset> presets_;
    std::vector<RecentVehicleEntry> recent_spawns_;
};

} // namespace vise_menu
