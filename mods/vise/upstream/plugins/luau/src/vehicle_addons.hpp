#pragma once

// Vehicle Forge session index, from zexrox/vise-forge (MIT),
// plugins/vise-menu/src/addon_index.hpp and docs/API.md.
//
// The catalog is one UTF-8 file, not a walk of mods/stream:
//   <root>/VehicleForge/addons.tsv
//   <root>/VehicleSDKStudio/addons.tsv   (only when the current file is absent)
// An empty current file is authoritative. A current file that exists but is not a
// regular file (symlink, directory, unreadable status) is not replaced by the legacy
// file. Each record is "id<TAB>sixteen lowercase hex digits<TAB>display name".
// The hash is model_hash64(id). At most 256 valid records are kept.

#include <algorithm>
#include <cctype>
#include <cmath>
#include <cstdint>
#include <filesystem>
#include <fstream>
#include <limits>
#include <optional>
#include <string>
#include <string_view>
#include <system_error>
#include <utility>
#include <vector>

namespace vise::luau {

inline constexpr std::size_t kMaxAddonEntries = 256u;
inline constexpr std::size_t kMaxAddonIdBytes = 64u;
inline constexpr std::size_t kMaxAddonNameBytes = 64u;
inline constexpr std::size_t kMaxAddonQueryBytes = 128u;
inline constexpr std::uintmax_t kMaxAddonManifestBytes = 64u * 1024u;
inline constexpr std::uintmax_t kMaxAddonConfigBytes = 64u * 1024u;
inline constexpr std::uint64_t kMaxExactAddonHashNumber = 9007199254740992ull; // 2^53

// Case-insensitive MurmurHash3_x64_128, seed 0, low 64 bits.
// Same mix as zexrox/vise-forge natives::model_hash64 (MIT).
[[nodiscard]] constexpr std::uint64_t model_hash64(std::string_view text) noexcept
{
    constexpr std::uint64_t c1 = 0x87c37b91114253d5ULL;
    constexpr std::uint64_t c2 = 0x4cf5ad432745937fULL;

    auto rotl64 = [](std::uint64_t x, unsigned r) noexcept -> std::uint64_t {
        return (x << r) | (x >> (64u - r));
    };
    auto fmix64 = [](std::uint64_t k) noexcept -> std::uint64_t {
        k ^= k >> 33u;
        k *= 0xff51afd7ed558ccdULL;
        k ^= k >> 33u;
        k *= 0xc4ceb9fe1a85ec53ULL;
        k ^= k >> 33u;
        return k;
    };
    auto lower_byte = [&](std::size_t idx) noexcept -> std::uint8_t {
        unsigned char c = static_cast<unsigned char>(text[idx]);
        if (c >= 'A' && c <= 'Z')
            c = static_cast<unsigned char>(c + ('a' - 'A'));
        return static_cast<std::uint8_t>(c);
    };

    const std::size_t len = text.size();
    const std::size_t nblocks = len / 16u;
    std::uint64_t h1 = 0u;
    std::uint64_t h2 = 0u;

    for (std::size_t i = 0u; i < nblocks; ++i) {
        std::uint64_t k1 = 0u;
        std::uint64_t k2 = 0u;
        const std::size_t base = i * 16u;
        for (std::size_t b = 0u; b < 8u; ++b) {
            k1 |= static_cast<std::uint64_t>(lower_byte(base + b)) << (b * 8u);
            k2 |= static_cast<std::uint64_t>(lower_byte(base + 8u + b)) << (b * 8u);
        }
        k1 *= c1;
        k1 = rotl64(k1, 31u);
        k1 *= c2;
        h1 ^= k1;
        h1 = rotl64(h1, 27u);
        h1 += h2;
        h1 = h1 * 5u + 0x52dce729u;
        k2 *= c2;
        k2 = rotl64(k2, 33u);
        k2 *= c1;
        h2 ^= k2;
        h2 = rotl64(h2, 31u);
        h2 += h1;
        h2 = h2 * 5u + 0x38495ab5u;
    }

    const std::size_t tail = nblocks * 16u;
    std::uint64_t k1 = 0u;
    std::uint64_t k2 = 0u;
    switch (len & 15u) {
    case 15u: k2 ^= static_cast<std::uint64_t>(lower_byte(tail + 14u)) << 48u; [[fallthrough]];
    case 14u: k2 ^= static_cast<std::uint64_t>(lower_byte(tail + 13u)) << 40u; [[fallthrough]];
    case 13u: k2 ^= static_cast<std::uint64_t>(lower_byte(tail + 12u)) << 32u; [[fallthrough]];
    case 12u: k2 ^= static_cast<std::uint64_t>(lower_byte(tail + 11u)) << 24u; [[fallthrough]];
    case 11u: k2 ^= static_cast<std::uint64_t>(lower_byte(tail + 10u)) << 16u; [[fallthrough]];
    case 10u: k2 ^= static_cast<std::uint64_t>(lower_byte(tail + 9u)) << 8u; [[fallthrough]];
    case 9u:
        k2 ^= static_cast<std::uint64_t>(lower_byte(tail + 8u));
        k2 *= c2;
        k2 = rotl64(k2, 33u);
        k2 *= c1;
        h2 ^= k2;
        [[fallthrough]];
    case 8u: k1 ^= static_cast<std::uint64_t>(lower_byte(tail + 7u)) << 56u; [[fallthrough]];
    case 7u: k1 ^= static_cast<std::uint64_t>(lower_byte(tail + 6u)) << 48u; [[fallthrough]];
    case 6u: k1 ^= static_cast<std::uint64_t>(lower_byte(tail + 5u)) << 40u; [[fallthrough]];
    case 5u: k1 ^= static_cast<std::uint64_t>(lower_byte(tail + 4u)) << 32u; [[fallthrough]];
    case 4u: k1 ^= static_cast<std::uint64_t>(lower_byte(tail + 3u)) << 24u; [[fallthrough]];
    case 3u: k1 ^= static_cast<std::uint64_t>(lower_byte(tail + 2u)) << 16u; [[fallthrough]];
    case 2u: k1 ^= static_cast<std::uint64_t>(lower_byte(tail + 1u)) << 8u; [[fallthrough]];
    case 1u:
        k1 ^= static_cast<std::uint64_t>(lower_byte(tail + 0u));
        k1 *= c1;
        k1 = rotl64(k1, 31u);
        k1 *= c2;
        h1 ^= k1;
        break;
    default:
        break;
    }

    h1 ^= static_cast<std::uint64_t>(len);
    h2 ^= static_cast<std::uint64_t>(len);
    h1 += h2;
    h2 += h1;
    h1 = fmix64(h1);
    h2 = fmix64(h2);
    h1 += h2;
    return h1;
}

static_assert(model_hash64("forge_kestrel") == 0xb9b296cd940e3afeULL);

struct VehicleAddon {
    std::string id;
    std::string name;
    std::string model;
    std::string hash;
    std::uint64_t hash_value = 0u;
    std::string maker;
    std::string category;
    std::string path;
};

enum class AddonQueryKind : std::uint8_t { invalid, name, hash };

struct AddonQuery {
    AddonQueryKind kind = AddonQueryKind::invalid;
    std::string name;
    std::uint64_t hash = 0u;
};

namespace vehicle_addon_detail {

[[nodiscard]] inline bool is_addon_id_char(unsigned char c) noexcept
{
    return (c >= 'a' && c <= 'z') || (c >= '0' && c <= '9') || c == '_';
}

[[nodiscard]] inline bool is_lower_hex(unsigned char c) noexcept
{
    return (c >= '0' && c <= '9') || (c >= 'a' && c <= 'f');
}

[[nodiscard]] inline bool is_hex(unsigned char c) noexcept
{
    return is_lower_hex(c) || (c >= 'A' && c <= 'F');
}

[[nodiscard]] inline int hex_value(unsigned char c) noexcept
{
    if (c >= '0' && c <= '9')
        return c - '0';
    if (c >= 'a' && c <= 'f')
        return c - 'a' + 10;
    if (c >= 'A' && c <= 'F')
        return c - 'A' + 10;
    return -1;
}

[[nodiscard]] inline bool ascii_iequals(std::string_view left, std::string_view right) noexcept
{
    if (left.size() != right.size())
        return false;
    for (std::size_t i = 0u; i < left.size(); ++i) {
        unsigned char a = static_cast<unsigned char>(left[i]);
        unsigned char b = static_cast<unsigned char>(right[i]);
        if (a >= 'A' && a <= 'Z')
            a = static_cast<unsigned char>(a - 'A' + 'a');
        if (b >= 'A' && b <= 'Z')
            b = static_cast<unsigned char>(b - 'A' + 'a');
        if (a != b)
            return false;
    }
    return true;
}

[[nodiscard]] inline bool valid_id(std::string_view id) noexcept
{
    if (id.empty() || id.size() > kMaxAddonIdBytes)
        return false;
    for (unsigned char c : id) {
        if (!is_addon_id_char(c))
            return false;
    }
    return true;
}

[[nodiscard]] inline bool valid_name(std::string_view name) noexcept
{
    if (name.empty() || name.size() > kMaxAddonNameBytes)
        return false;
    for (unsigned char c : name) {
        if (c < 0x20u || c == 0x7Fu)
            return false;
    }
    return true;
}

[[nodiscard]] inline bool parse_hash16(std::string_view text, std::uint64_t& out) noexcept
{
    if (text.size() != 16u)
        return false;
    std::uint64_t value = 0u;
    for (unsigned char c : text) {
        if (!is_lower_hex(c))
            return false;
        value = (value << 4u) | static_cast<std::uint64_t>(hex_value(c));
    }
    out = value;
    return true;
}

enum class IndexStatus : std::uint8_t { absent, rejected, regular };

[[nodiscard]] inline IndexStatus index_status(const std::filesystem::path& file) noexcept
{
    std::error_code ec;
    const auto state = std::filesystem::symlink_status(file, ec);
    if (state.type() == std::filesystem::file_type::not_found &&
        (!ec || ec == std::errc::no_such_file_or_directory))
        return IndexStatus::absent;
    if (ec || !std::filesystem::is_regular_file(state))
        return IndexStatus::rejected;
    return IndexStatus::regular;
}

enum class ResolveStatus : std::uint8_t { absent, rejected, ready };

struct ResolvedIndex {
    ResolveStatus status = ResolveStatus::absent;
    std::filesystem::path path;
};

// A symlinked VehicleForge / VehicleSDKStudio directory is not followed.
[[nodiscard]] inline IndexStatus folder_index_status(const std::filesystem::path& local,
                                                     const char* folder)
{
    std::error_code ec;
    const auto dir = local / folder;
    const auto dir_state = std::filesystem::symlink_status(dir, ec);
    if (dir_state.type() == std::filesystem::file_type::not_found &&
        (!ec || ec == std::errc::no_such_file_or_directory))
        return IndexStatus::absent;
    if (ec || dir_state.type() == std::filesystem::file_type::symlink ||
        !std::filesystem::is_directory(dir_state))
        return IndexStatus::rejected;
    return index_status(dir / "addons.tsv");
}

// Mirrors forge_index::open: legacy is consulted only when the current index is absent.
[[nodiscard]] inline ResolvedIndex resolve_index(const std::filesystem::path& local)
{
    const IndexStatus current_status = folder_index_status(local, "VehicleForge");
    if (current_status == IndexStatus::rejected)
        return {ResolveStatus::rejected, {}};
    if (current_status == IndexStatus::regular)
        return {ResolveStatus::ready, local / "VehicleForge" / "addons.tsv"};

    const IndexStatus legacy_status = folder_index_status(local, "VehicleSDKStudio");
    if (legacy_status == IndexStatus::regular)
        return {ResolveStatus::ready, local / "VehicleSDKStudio" / "addons.tsv"};
    if (legacy_status == IndexStatus::rejected)
        return {ResolveStatus::rejected, {}};
    return {};
}

[[nodiscard]] inline std::string path_utf8_generic(const std::filesystem::path& path)
{
    const std::u8string text = path.generic_u8string();
    return std::string(reinterpret_cast<const char*>(text.data()), text.size());
}

[[nodiscard]] inline std::filesystem::path utf8_path(std::string_view utf8)
{
    std::u8string bytes;
    bytes.reserve(utf8.size());
    for (unsigned char ch : utf8)
        bytes.push_back(static_cast<char8_t>(ch));
    return std::filesystem::path(bytes);
}

[[nodiscard]] inline bool read_regular_file(const std::filesystem::path& file,
                                            std::uintmax_t max_bytes,
                                            std::string& out) noexcept
{
    out.clear();
    try {
        if (index_status(file) != IndexStatus::regular)
            return false;
        std::error_code ec;
        const auto size = std::filesystem::file_size(file, ec);
        if (ec || size > max_bytes)
            return false;
        if (size > static_cast<std::uintmax_t>(std::numeric_limits<std::streamsize>::max()))
            return false;
        std::ifstream in(file, std::ios::binary);
        if (!in)
            return false;
        if (size == 0u)
            return true;
        out.resize(static_cast<std::size_t>(size));
        const auto bytes = static_cast<std::streamsize>(size);
        in.read(out.data(), bytes);
        if (in.gcount() != bytes) {
            out.clear();
            return false;
        }
        return true;
    } catch (...) {
        out.clear();
        return false;
    }
}

inline void parse_manifest(std::string_view text, const std::string& path_utf8,
                           std::vector<VehicleAddon>& out)
{
    if (text.size() >= 3u && static_cast<unsigned char>(text[0]) == 0xEFu &&
        static_cast<unsigned char>(text[1]) == 0xBBu &&
        static_cast<unsigned char>(text[2]) == 0xBFu)
        text.remove_prefix(3u);

    std::size_t cursor = 0u;
    while (cursor < text.size() && out.size() < kMaxAddonEntries) {
        const std::size_t end = text.find('\n', cursor);
        const std::size_t line_end = end == std::string_view::npos ? text.size() : end;
        std::string_view line = text.substr(cursor, line_end - cursor);
        cursor = line_end < text.size() ? line_end + 1u : text.size();
        if (!line.empty() && line.back() == '\r')
            line.remove_suffix(1u);
        if (line.empty())
            continue;

        const std::size_t tab1 = line.find('\t');
        if (tab1 == std::string_view::npos)
            continue;
        const std::size_t tab2 = line.find('\t', tab1 + 1u);
        if (tab2 == std::string_view::npos)
            continue;
        if (line.find('\t', tab2 + 1u) != std::string_view::npos)
            continue;

        const std::string_view id = line.substr(0u, tab1);
        const std::string_view hash_text = line.substr(tab1 + 1u, tab2 - (tab1 + 1u));
        const std::string_view name = line.substr(tab2 + 1u);
        if (!valid_id(id) || !valid_name(name))
            continue;
        std::uint64_t hash_value = 0u;
        if (!parse_hash16(hash_text, hash_value))
            continue;
        if (hash_value != model_hash64(id))
            continue;

        bool duplicate = false;
        for (const auto& existing : out) {
            if (existing.id.size() == id.size() &&
                std::equal(id.begin(), id.end(), existing.id.begin())) {
                duplicate = true;
                break;
            }
        }
        if (duplicate)
            continue;

        VehicleAddon addon;
        addon.id.assign(id);
        addon.name.assign(name);
        addon.model = addon.id;
        addon.hash.assign(hash_text);
        addon.hash_value = hash_value;
        addon.path = path_utf8;
        out.push_back(std::move(addon));
    }
}

[[nodiscard]] inline std::vector<VehicleAddon> read_index(const std::filesystem::path& file)
{
    std::string bytes;
    if (!read_regular_file(file, kMaxAddonManifestBytes, bytes))
        return {};
    std::vector<VehicleAddon> out;
    out.reserve(8u);
    parse_manifest(bytes, path_utf8_generic(file), out);
    return out;
}

[[nodiscard]] inline bool has_parent_segment(std::string_view text) noexcept
{
    std::size_t i = 0u;
    while (i <= text.size()) {
        const std::size_t slash = text.find_first_of("/\\", i);
        const std::size_t end = slash == std::string_view::npos ? text.size() : slash;
        if (text.substr(i, end - i) == "..")
            return true;
        if (slash == std::string_view::npos)
            break;
        i = slash + 1u;
    }
    return false;
}

[[nodiscard]] inline bool stream_dir_acceptable(std::string_view text) noexcept
{
    if (text.empty() || text.size() > 240u || has_parent_segment(text))
        return false;
    for (unsigned char c : text) {
        if (c < 0x20u || c == 0x7Fu)
            return false;
    }
    return true;
}

[[nodiscard]] inline std::optional<std::string> stream_dir_from_ini(std::string_view text)
{
    if (text.size() >= 3u && static_cast<unsigned char>(text[0]) == 0xEFu &&
        static_cast<unsigned char>(text[1]) == 0xBBu &&
        static_cast<unsigned char>(text[2]) == 0xBFu)
        text.remove_prefix(3u);

    bool in_vfs = true;
    std::string found;
    std::size_t pos = 0u;
    while (pos < text.size()) {
        const std::size_t eol = text.find('\n', pos);
        const std::size_t line_end = eol == std::string_view::npos ? text.size() : eol;
        std::string_view line = text.substr(pos, line_end - pos);
        pos = line_end < text.size() ? line_end + 1u : text.size();
        if (!line.empty() && line.back() == '\r')
            line.remove_suffix(1u);
        while (!line.empty() && (line.front() == ' ' || line.front() == '\t'))
            line.remove_prefix(1u);
        while (!line.empty() && (line.back() == ' ' || line.back() == '\t'))
            line.remove_suffix(1u);
        if (line.empty() || line.front() == '#' || line.front() == ';')
            continue;
        if (line.front() == '[') {
            const std::size_t close = line.find(']');
            if (close == std::string_view::npos)
                continue;
            std::string_view section = line.substr(1u, close - 1u);
            while (!section.empty() && (section.front() == ' ' || section.front() == '\t'))
                section.remove_prefix(1u);
            while (!section.empty() && (section.back() == ' ' || section.back() == '\t'))
                section.remove_suffix(1u);
            in_vfs = section.size() == 3u &&
                     (section[0] == 'v' || section[0] == 'V') &&
                     (section[1] == 'f' || section[1] == 'F') &&
                     (section[2] == 's' || section[2] == 'S');
            continue;
        }
        if (!in_vfs)
            continue;
        const std::size_t eq = line.find('=');
        if (eq == std::string_view::npos)
            continue;
        std::string_view key = line.substr(0u, eq);
        std::string_view val = line.substr(eq + 1u);
        while (!key.empty() && (key.back() == ' ' || key.back() == '\t'))
            key.remove_suffix(1u);
        while (!val.empty() && (val.front() == ' ' || val.front() == '\t'))
            val.remove_prefix(1u);
        while (!val.empty() && (val.back() == ' ' || val.back() == '\t'))
            val.remove_suffix(1u);
        const std::size_t comment = val.find_first_of("#;");
        if (comment != std::string_view::npos) {
            val = val.substr(0u, comment);
            while (!val.empty() && (val.back() == ' ' || val.back() == '\t'))
                val.remove_suffix(1u);
        }
        if (val.size() >= 2u &&
            ((val.front() == '"' && val.back() == '"') || (val.front() == '\'' && val.back() == '\'')))
            val = val.substr(1u, val.size() - 2u);
        bool key_match = key.size() == 10u;
        constexpr char expected[] = "stream_dir";
        for (std::size_t i = 0u; key_match && i < 10u; ++i) {
            unsigned char c = static_cast<unsigned char>(key[i]);
            if (c >= 'A' && c <= 'Z')
                c = static_cast<unsigned char>(c - 'A' + 'a');
            if (c != static_cast<unsigned char>(expected[i]))
                key_match = false;
        }
        if (!key_match || !stream_dir_acceptable(val))
            continue;
        found.assign(val);
    }
    if (found.empty())
        return std::nullopt;
    return found;
}

[[nodiscard]] inline std::optional<std::string> read_stream_dir_setting(
    const std::filesystem::path& ini_path)
{
    std::string bytes;
    if (!read_regular_file(ini_path, kMaxAddonConfigBytes, bytes))
        return std::nullopt;
    return stream_dir_from_ini(bytes);
}

} // namespace vehicle_addon_detail

[[nodiscard]] inline std::vector<VehicleAddon> list_vehicle_addons_with_fallback(
    const std::filesystem::path& root,
    const std::filesystem::path& fallback_root)
{
    try {
        vehicle_addon_detail::ResolvedIndex resolved{};
        if (!root.empty()) {
            std::error_code ec;
            if (std::filesystem::is_directory(root, ec) && !ec) {
                // Two fixed locations. No directory walk, so a large mods/stream cannot stall this.
                resolved = vehicle_addon_detail::resolve_index(root);
                if (resolved.status == vehicle_addon_detail::ResolveStatus::rejected)
                    return {};
                if (resolved.status == vehicle_addon_detail::ResolveStatus::absent) {
                    const auto mods = root / "mods";
                    const auto nested = mods / "stream";
                    std::error_code nested_ec;
                    const auto mods_state = std::filesystem::symlink_status(mods, nested_ec);
                    const auto stream_state = std::filesystem::symlink_status(nested, nested_ec);
                    if (!nested_ec &&
                        mods_state.type() == std::filesystem::file_type::directory &&
                        stream_state.type() == std::filesystem::file_type::directory)
                        resolved = vehicle_addon_detail::resolve_index(nested);
                }
            }
        }
        if (resolved.status == vehicle_addon_detail::ResolveStatus::rejected)
            return {};
        if (resolved.status == vehicle_addon_detail::ResolveStatus::absent && !fallback_root.empty()) {
            std::error_code ec;
            if (std::filesystem::is_directory(fallback_root, ec) && !ec)
                resolved = vehicle_addon_detail::resolve_index(fallback_root);
        }
        if (resolved.status != vehicle_addon_detail::ResolveStatus::ready)
            return {};
        return vehicle_addon_detail::read_index(resolved.path);
    } catch (...) {
        return {};
    }
}

[[nodiscard]] inline std::vector<VehicleAddon> list_vehicle_addons(
    const std::filesystem::path& root)
{
    return list_vehicle_addons_with_fallback(root, {});
}

[[nodiscard]] inline bool addon_hash_from_number(double value, std::uint64_t& out) noexcept
{
    if (!std::isfinite(value) || value < 0.0 ||
        value > static_cast<double>(kMaxExactAddonHashNumber))
        return false;
    if (std::floor(value) != value)
        return false;
    out = static_cast<std::uint64_t>(value);
    return true;
}

[[nodiscard]] inline AddonQuery parse_addon_query(std::string_view text)
{
    AddonQuery query;
    while (!text.empty() && (text.front() == ' ' || text.front() == '\t'))
        text.remove_prefix(1u);
    while (!text.empty() && (text.back() == ' ' || text.back() == '\t'))
        text.remove_suffix(1u);
    if (text.empty() || text.size() > kMaxAddonQueryBytes)
        return query;
    for (unsigned char c : text) {
        if (c < 0x20u || c == 0x7Fu)
            return query;
    }

    const bool prefixed = text.size() >= 2u && text[0] == '0' && (text[1] == 'x' || text[1] == 'X');
    if (prefixed) {
        const std::string_view digits = text.substr(2u);
        if (digits.empty() || digits.size() > 16u)
            return query;
        std::uint64_t value = 0u;
        for (unsigned char c : digits) {
            if (!vehicle_addon_detail::is_hex(c))
                return query;
            value = (value << 4u) | static_cast<std::uint64_t>(vehicle_addon_detail::hex_value(c));
        }
        query.kind = AddonQueryKind::hash;
        query.hash = value;
        query.name.assign(digits);
        return query;
    }

    bool hex16 = text.size() == 16u;
    for (std::size_t i = 0u; hex16 && i < text.size(); ++i)
        hex16 = vehicle_addon_detail::is_hex(static_cast<unsigned char>(text[i]));
    if (hex16) {
        std::uint64_t value = 0u;
        for (unsigned char c : text)
            value = (value << 4u) | static_cast<std::uint64_t>(vehicle_addon_detail::hex_value(c));
        query.kind = AddonQueryKind::hash;
        query.hash = value;
        query.name.assign(text);
        return query;
    }

    query.kind = AddonQueryKind::name;
    query.name.assign(text);
    return query;
}

[[nodiscard]] inline bool addon_matches(const VehicleAddon& addon, const AddonQuery& query) noexcept
{
    if (query.kind == AddonQueryKind::invalid)
        return false;
    if (query.kind == AddonQueryKind::hash && addon.hash_value == query.hash)
        return true;
    if (vehicle_addon_detail::ascii_iequals(addon.id, query.name))
        return true;
    if (vehicle_addon_detail::ascii_iequals(addon.model, query.name))
        return true;
    if (vehicle_addon_detail::ascii_iequals(addon.name, query.name))
        return true;
    return false;
}

[[nodiscard]] inline bool any_addon_matches(const std::vector<VehicleAddon>& addons,
                                            const AddonQuery& query) noexcept
{
    for (const auto& addon : addons) {
        if (addon_matches(addon, query))
            return true;
    }
    return false;
}

// Game root is the parent of the scripts directory. stream_dir comes from
// <game>/vise-vfs.ini or <scripts>/vise-vfs.ini ([vfs] stream_dir), else mods/stream.
[[nodiscard]] inline std::filesystem::path vehicle_addon_root_for_scripts_dir(
    const std::filesystem::path& scripts_dir) noexcept
{
    try {
        if (scripts_dir.empty())
            return {};
        std::error_code ec;
        if (!std::filesystem::is_directory(scripts_dir, ec) || ec)
            return {};
        const std::filesystem::path game_root = scripts_dir.parent_path();
        std::optional<std::string> configured =
            vehicle_addon_detail::read_stream_dir_setting(game_root / "vise-vfs.ini");
        if (!configured)
            configured = vehicle_addon_detail::read_stream_dir_setting(scripts_dir / "vise-vfs.ini");
        if (configured) {
            const std::filesystem::path raw = vehicle_addon_detail::utf8_path(*configured);
            const std::filesystem::path normal = raw.lexically_normal();
            bool escapes = false;
            for (const auto& part : normal) {
                if (part == "..")
                    escapes = true;
            }
            if (!escapes) {
                if (normal.is_absolute())
                    return normal;
                return (game_root / normal).lexically_normal();
            }
        }
        return game_root / "mods" / "stream";
    } catch (...) {
        return {};
    }
}

} // namespace vise::luau
