#pragma once

#include <algorithm>
#include <cstdint>
#include <filesystem>
#include <fstream>
#include <istream>
#include <optional>
#include <string>
#include <string_view>
#include <system_error>
#include <utility>
#include <vector>

// Vehicle Forge install index. Portable C++20: no Windows headers.
// Column layout is id<TAB>16-lowercase-hex<TAB>display name.
namespace forge_index {

inline constexpr std::size_t kMaxAddonPackages = 256;
inline constexpr std::size_t kMaxAddonIdLength = 48;
inline constexpr std::size_t kMaxAddonNameLength = 400;

struct AddonPackage {
    std::string id;
    std::string name;
    std::uint64_t hash = 0;
};

[[nodiscard]] inline std::ifstream open_regular_file(const std::filesystem::path& path) {
    std::error_code ec;
    const auto state = std::filesystem::symlink_status(path, ec);
    if (ec || !std::filesystem::is_regular_file(state)) {
        return {};
    }
    return std::ifstream(path);
}

[[nodiscard]] inline std::ifstream open(const std::filesystem::path& local) {
    // An empty current index is authoritative. Never fall back on read errors.
    std::error_code ec;
    const auto current = local / "VehicleForge" / "addons.tsv";
    const auto state = std::filesystem::symlink_status(current, ec);
    if (state.type() == std::filesystem::file_type::not_found &&
        (!ec || ec == std::errc::no_such_file_or_directory)) {
        return open_regular_file(local / "VehicleSDKStudio" / "addons.tsv");
    }
    if (ec || !std::filesystem::is_regular_file(state)) {
        return {};
    }
    return std::ifstream(current);
}

[[nodiscard]] inline bool addon_id_ok(std::string_view id) noexcept {
    if (id.empty() || id.size() > kMaxAddonIdLength) {
        return false;
    }
    return id.find_first_not_of("abcdefghijklmnopqrstuvwxyz0123456789_") == std::string_view::npos;
}

[[nodiscard]] inline bool addon_name_ok(std::string_view name) noexcept {
    if (name.empty() || name.size() > kMaxAddonNameLength) {
        return false;
    }
    for (const char ch : name) {
        const auto c = static_cast<unsigned char>(ch);
        if (c < 0x20u || c == 0x7Fu) {
            return false;
        }
    }
    return true;
}

[[nodiscard]] inline std::optional<std::uint64_t> parse_hex64(std::string_view hex) noexcept {
    if (hex.size() != 16) {
        return std::nullopt;
    }
    std::uint64_t value = 0;
    for (const char ch : hex) {
        const auto c = static_cast<unsigned char>(ch);
        std::uint64_t digit = 0;
        if (c >= static_cast<unsigned char>('0') && c <= static_cast<unsigned char>('9')) {
            digit = static_cast<std::uint64_t>(c - static_cast<unsigned char>('0'));
        } else if (c >= static_cast<unsigned char>('a') && c <= static_cast<unsigned char>('f')) {
            digit = static_cast<std::uint64_t>(c - static_cast<unsigned char>('a')) + 10u;
        } else {
            return std::nullopt;
        }
        value = (value << 4u) | digit;
    }
    return value;
}

[[nodiscard]] inline unsigned char ascii_lower_byte(unsigned char c) noexcept {
    if (c >= static_cast<unsigned char>('A') && c <= static_cast<unsigned char>('Z')) {
        return static_cast<unsigned char>(c - static_cast<unsigned char>('A') + static_cast<unsigned char>('a'));
    }
    return c;
}

[[nodiscard]] inline int ascii_icase_cmp(std::string_view left, std::string_view right) noexcept {
    const std::size_t n = left.size() < right.size() ? left.size() : right.size();
    for (std::size_t i = 0; i < n; ++i) {
        const unsigned char a = ascii_lower_byte(static_cast<unsigned char>(left[i]));
        const unsigned char b = ascii_lower_byte(static_cast<unsigned char>(right[i]));
        if (a < b) {
            return -1;
        }
        if (a > b) {
            return 1;
        }
    }
    if (left.size() < right.size()) {
        return -1;
    }
    if (left.size() > right.size()) {
        return 1;
    }
    return 0;
}

[[nodiscard]] inline bool ascii_contains(std::string_view haystack, std::string_view needle) noexcept {
    if (needle.empty()) {
        return true;
    }
    if (needle.size() > haystack.size()) {
        return false;
    }
    for (std::size_t i = 0; i + needle.size() <= haystack.size(); ++i) {
        bool match = true;
        for (std::size_t j = 0; j < needle.size(); ++j) {
            if (ascii_lower_byte(static_cast<unsigned char>(haystack[i + j])) !=
                ascii_lower_byte(static_cast<unsigned char>(needle[j]))) {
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

[[nodiscard]] inline bool is_ascii_whitespace(unsigned char c) noexcept {
    return c == static_cast<unsigned char>(' ') || c == static_cast<unsigned char>('\t') ||
           c == static_cast<unsigned char>('\n') || c == static_cast<unsigned char>('\r') ||
           c == static_cast<unsigned char>('\f') || c == static_cast<unsigned char>('\v');
}

[[nodiscard]] inline std::string_view trim_ascii_whitespace(std::string_view text) noexcept {
    while (!text.empty() && is_ascii_whitespace(static_cast<unsigned char>(text.front()))) {
        text.remove_prefix(1u);
    }
    while (!text.empty() && is_ascii_whitespace(static_cast<unsigned char>(text.back()))) {
        text.remove_suffix(1u);
    }
    return text;
}

inline void format_hash_hex16(std::uint64_t hash, char* out) noexcept {
    static constexpr char kDigits[] = "0123456789abcdef";
    for (int i = 15; i >= 0; --i) {
        out[i] = kDigits[static_cast<std::size_t>(hash & 0xFu)];
        hash >>= 4u;
    }
}

// Latest row for an id wins. Display order is ASCII case-insensitive name, then id.
inline void normalize_addons(std::vector<AddonPackage>& packages) {
    std::vector<AddonPackage> unique;
    unique.reserve(packages.size());
    for (auto& package : packages) {
        const auto existing = std::find_if(unique.begin(), unique.end(),
                                            [&](const AddonPackage& row) { return row.id == package.id; });
        if (existing == unique.end()) {
            unique.push_back(std::move(package));
        } else {
            *existing = std::move(package);
        }
    }
    std::sort(unique.begin(), unique.end(), [](const AddonPackage& a, const AddonPackage& b) {
        const int by_name = ascii_icase_cmp(a.name, b.name);
        if (by_name != 0) {
            return by_name < 0;
        }
        return a.id < b.id;
    });
    packages = std::move(unique);
}

// Malformed rows are skipped by the caller. A matching model hash is required so a
// hand-edited hex column cannot point at a different vehicle than the id.
template <typename HashFn>
[[nodiscard]] inline std::optional<AddonPackage> parse_addon_line(std::string_view line, HashFn&& hash_fn) {
    constexpr std::size_t kMaxLine = kMaxAddonIdLength + kMaxAddonNameLength + 32u;
    std::string copy(line);
    while (!copy.empty() && copy.back() == '\r') {
        copy.pop_back();
    }
    if (copy.empty() || copy.size() > kMaxLine) {
        return std::nullopt;
    }
    const auto tab1 = copy.find('\t');
    if (tab1 == std::string::npos) {
        return std::nullopt;
    }
    const auto tab2 = copy.find('\t', tab1 + 1u);
    if (tab2 == std::string::npos) {
        return std::nullopt;
    }
    const std::string id = copy.substr(0u, tab1);
    const std::string hex = copy.substr(tab1 + 1u, tab2 - tab1 - 1u);
    std::string name = copy.substr(tab2 + 1u);
    if (!addon_id_ok(id) || !addon_name_ok(name)) {
        return std::nullopt;
    }
    const auto hex_hash = parse_hex64(hex);
    if (!hex_hash.has_value()) {
        return std::nullopt;
    }
    const auto hash = static_cast<std::uint64_t>(hash_fn(std::string_view(id)));
    if (hash == 0u || hash != *hex_hash) {
        return std::nullopt;
    }
    return AddonPackage{id, std::move(name), hash};
}

template <typename HashFn>
[[nodiscard]] inline std::vector<AddonPackage> load_addons(std::istream& in, HashFn hash_fn,
                                                           std::size_t limit = kMaxAddonPackages) {
    std::vector<AddonPackage> result;
    if (limit == 0u) {
        return result;
    }
    std::string line;
    while (std::getline(in, line)) {
        auto parsed = parse_addon_line(line, hash_fn);
        if (!parsed) {
            continue;
        }
        const auto existing = std::find_if(result.begin(), result.end(),
                                            [&](const AddonPackage& row) { return row.id == parsed->id; });
        if (existing != result.end()) {
            *existing = std::move(*parsed);
            continue;
        }
        if (result.size() < limit) {
            result.push_back(std::move(*parsed));
        }
    }
    normalize_addons(result);
    return result;
}

// Empty or all-whitespace query returns every package. Otherwise a case-insensitive
// ASCII substring match against the display name, model id, or 16-char lowercase hash.
[[nodiscard]] inline std::vector<AddonPackage> filter_addons(const std::vector<AddonPackage>& packages,
                                                             std::string_view query) {
    const std::string_view needle = trim_ascii_whitespace(query);
    if (needle.empty()) {
        return packages;
    }
    std::vector<AddonPackage> matches;
    matches.reserve(packages.size());
    for (const AddonPackage& package : packages) {
        char hex[16]{};
        format_hash_hex16(package.hash, hex);
        const std::string_view hex_view(hex, 16u);
        if (ascii_contains(package.name, needle) || ascii_contains(package.id, needle) ||
            ascii_contains(hex_view, needle)) {
            matches.push_back(package);
        }
    }
    return matches;
}

template <typename HashFn>
[[nodiscard]] inline std::vector<AddonPackage> load_index(const std::filesystem::path& local, HashFn hash_fn) {
    auto in = open(local);
    if (!in) {
        return {};
    }
    return load_addons(in, std::move(hash_fn));
}

} // namespace forge_index
