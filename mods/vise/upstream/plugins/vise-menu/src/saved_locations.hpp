#pragma once

#include "menu_settings.hpp"

#include <algorithm>
#include <cctype>
#include <cmath>
#include <cstddef>
#include <cstdint>
#include <cstdio>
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

inline constexpr std::size_t kMaxSavedLocations = 64u;
inline constexpr std::uintmax_t kMaxSavedLocationsFileBytes = 512u * 1024u;
inline constexpr std::wstring_view kSavedLocationsFileName = L"saved_locations.json";

struct SavedLocation {
    std::string name;
    float x = 0.0f;
    float y = 0.0f;
    float z = 0.0f;
    float heading_deg = 0.0f;
    std::string zone_name;
};

namespace saved_loc_detail {

[[nodiscard]] inline float normalize_deg(float deg) noexcept {
    if (!std::isfinite(deg)) {
        return 0.0f;
    }
    float wrapped = std::fmod(deg, 360.0f);
    if (wrapped < 0.0f) {
        wrapped += 360.0f;
    }
    if (wrapped >= 360.0f || wrapped == -0.0f) {
        wrapped = 0.0f;
    }
    return wrapped;
}

[[nodiscard]] inline std::string to_lower_ascii(std::string_view s) {
    std::string out;
    out.reserve(s.size());
    for (char c : s) {
        out.push_back(static_cast<char>(std::tolower(static_cast<unsigned char>(c))));
    }
    return out;
}

} // namespace saved_loc_detail

[[nodiscard]] inline SavedLocation sanitize_saved_location(SavedLocation loc) {
    loc.zone_name = menu_settings_detail::sanitize_bookmark_name(loc.zone_name);
    if (loc.zone_name.empty()) {
        loc.zone_name = "Leonida";
    }
    loc.name = menu_settings_detail::sanitize_bookmark_name(loc.name);
    if (loc.name.empty()) {
        loc.name = loc.zone_name;
    }
    loc.x = std::isfinite(loc.x) ? std::clamp(loc.x, -50000.0f, 50000.0f) : 0.0f;
    loc.y = std::isfinite(loc.y) ? std::clamp(loc.y, -50000.0f, 50000.0f) : 0.0f;
    loc.z = std::isfinite(loc.z) ? std::clamp(loc.z, -5000.0f, 50000.0f) : 0.0f;
    loc.heading_deg = saved_loc_detail::normalize_deg(loc.heading_deg);
    return loc;
}

// Atomic JSON-backed store for custom saved teleport spots
// (%LOCALAPPDATA%\VISE\saved_locations.json).
class SavedLocationStore {
public:
    static constexpr std::size_t kMaxLocations = kMaxSavedLocations;

    [[nodiscard]] const std::vector<SavedLocation>& locations() const noexcept {
        return locations_;
    }

    [[nodiscard]] std::size_t size() const noexcept {
        return locations_.size();
    }

    [[nodiscard]] bool empty() const noexcept {
        return locations_.empty();
    }

    std::optional<SavedLocation> add_location(SavedLocation loc) {
        if (!std::isfinite(loc.x) || !std::isfinite(loc.y) || !std::isfinite(loc.z)) {
            return std::nullopt;
        }
        if (locations_.size() >= kMaxLocations) {
            return std::nullopt;
        }
        loc = sanitize_saved_location(std::move(loc));
        locations_.push_back(loc);
        return loc;
    }

    // Auto-names the spot using live zone/area name + slot number (e.g. "Vice Beach #1").
    std::optional<SavedLocation> add_auto_named(float x,
                                                float y,
                                                float z,
                                                float heading_deg,
                                                std::string_view zone_name) {
        if (!std::isfinite(x) || !std::isfinite(y) || !std::isfinite(z)) {
            return std::nullopt;
        }
        if (locations_.size() >= kMaxLocations) {
            return std::nullopt;
        }

        std::string clean_zone = menu_settings_detail::sanitize_bookmark_name(zone_name);
        if (clean_zone.empty()) {
            clean_zone = "Leonida";
        }

        constexpr std::size_t kMaxNameLen = 80u;
        std::size_t slot = 1u;
        std::string candidate;
        for (;;) {
            const std::string suffix = " #" + std::to_string(slot);
            const std::size_t max_prefix = (suffix.size() < kMaxNameLen) ? (kMaxNameLen - suffix.size()) : 0u;
            std::string prefix = clean_zone.substr(0u, std::min(clean_zone.size(), max_prefix));
            while (!prefix.empty() && std::isspace(static_cast<unsigned char>(prefix.back()))) {
                prefix.pop_back();
            }
            if (prefix.empty()) {
                prefix = "Leonida";
            }
            candidate = prefix + suffix;
            const std::string cand_lower = saved_loc_detail::to_lower_ascii(candidate);
            const bool exists = std::any_of(
                locations_.begin(), locations_.end(),
                [&cand_lower](const SavedLocation& loc) {
                    return saved_loc_detail::to_lower_ascii(loc.name) == cand_lower;
                });
            if (!exists) {
                break;
            }
            ++slot;
        }

        SavedLocation loc{};
        loc.name = std::move(candidate);
        loc.x = x;
        loc.y = y;
        loc.z = z;
        loc.heading_deg = heading_deg;
        loc.zone_name = std::move(clean_zone);
        return add_location(std::move(loc));
    }

    bool remove_at(std::size_t index, std::string* out_name = nullptr) {
        if (index >= locations_.size()) {
            return false;
        }
        if (out_name) {
            *out_name = locations_[index].name;
        }
        locations_.erase(locations_.begin() + static_cast<std::ptrdiff_t>(index));
        return true;
    }

    bool delete_last(std::string* out_name = nullptr) {
        if (locations_.empty()) {
            return false;
        }
        if (out_name) {
            *out_name = locations_.back().name;
        }
        locations_.pop_back();
        return true;
    }

    void clear() noexcept {
        locations_.clear();
    }

    [[nodiscard]] std::string serialize_json() const {
        std::ostringstream os;
        os << "{\n"
           << "  \"schema_version\": 1,\n"
           << "  \"locations\": [\n";
        for (std::size_t i = 0u; i < locations_.size(); ++i) {
            const auto& loc = locations_[i];
            char xb[32]{}, yb[32]{}, zb[32]{}, hb[32]{};
            std::snprintf(xb, sizeof(xb), "%.2f", static_cast<double>(loc.x));
            std::snprintf(yb, sizeof(yb), "%.2f", static_cast<double>(loc.y));
            std::snprintf(zb, sizeof(zb), "%.2f", static_cast<double>(loc.z));
            std::snprintf(hb, sizeof(hb), "%.2f", static_cast<double>(loc.heading_deg));
            os << "    {"
               << "\"name\": \"" << menu_settings_detail::escape_json(loc.name) << "\", "
               << "\"x\": " << xb << ", "
               << "\"y\": " << yb << ", "
               << "\"z\": " << zb << ", "
               << "\"heading_deg\": " << hb << ", "
               << "\"zone_name\": \"" << menu_settings_detail::escape_json(loc.zone_name) << "\""
               << "}";
            if (i + 1u < locations_.size()) {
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

        std::string_view arr;
        if (!menu_settings_detail::find_json_array(root, "locations", arr)) {
            return false;
        }
        if (arr.size() < 2u || arr.front() != '[' || arr.back() != ']') {
            return false;
        }

        std::vector<SavedLocation> parsed;
        std::size_t pos = 1u;
        const std::size_t end = arr.size() - 1u;
        while (pos < end && parsed.size() < kMaxLocations) {
            while (pos < end && (std::isspace(static_cast<unsigned char>(arr[pos])) || arr[pos] == ',')) {
                ++pos;
            }
            if (pos >= end) {
                break;
            }
            if (arr[pos] != '{') {
                return false;
            }
            const std::size_t obj_close = menu_settings_detail::find_matching_delim(arr, pos, '{', '}');
            if (obj_close == std::string_view::npos || obj_close > end) {
                return false;
            }
            const std::string_view obj = arr.substr(pos, obj_close - pos + 1u);
            pos = obj_close + 1u;

            double dx = 0.0;
            double dy = 0.0;
            double dz = 0.0;
            SavedLocation loc{};
            if (!menu_settings_detail::find_json_number(obj, "x", dx) ||
                !menu_settings_detail::find_json_number(obj, "y", dy) ||
                !menu_settings_detail::find_json_number(obj, "z", dz) ||
                !menu_settings_detail::try_double_to_float(dx, loc.x) ||
                !menu_settings_detail::try_double_to_float(dy, loc.y) ||
                !menu_settings_detail::try_double_to_float(dz, loc.z)) {
                continue;
            }

            double dhdg = 0.0;
            if (menu_settings_detail::find_json_number(obj, "heading_deg", dhdg)) {
                (void)menu_settings_detail::try_double_to_float(dhdg, loc.heading_deg);
            }
            (void)menu_settings_detail::find_json_string(obj, "name", loc.name);
            (void)menu_settings_detail::find_json_string(obj, "zone_name", loc.zone_name);

            parsed.push_back(sanitize_saved_location(std::move(loc)));
        }

        locations_ = std::move(parsed);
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
        if (ec || sz > kMaxSavedLocationsFileBytes) {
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
    std::vector<SavedLocation> locations_;
};

} // namespace vise_menu
