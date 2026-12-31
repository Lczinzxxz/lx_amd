#pragma once

// One-folder VISE package manifest (`packages/<id>/vise.mod.json`).
//
// This header is the single manifest contract shared by core and the Luau
// plugin. It is header-only on purpose: offline hosts can validate packages
// without linking core, and the parser has no dependency beyond the standard
// library.
//
// Manifest shape (see vise-packages-spec.md):
//
//   {
//     "schema": "vise.mod.v1",
//     "id": "vise_trailer",
//     "name": "Trailer Hoes",
//     "version": "0.4.4",
//     "entry": "scripts/main.luau",
//     "plugins": ["plugins/vise-trailer-cash.asi"],
//     "load_order": 0
//   }
//
// Required: schema, id. `entry` is optional (omit for asset-only or native-only
// packages). Unknown fields are ignored for forward compatibility. Only files
// listed in `plugins` load; discovery validates that any declared entry and
// every listed plugin exist as regular, non-symlink files inside the package
// directory. Game-asset subsystem directories (`stream/`, `textures/`,
// `patches/`, `overrides/`, `tables/`) are discovered by vise-vfs and vise-textures under
// a separate asset-tier cap.

#include <algorithm>
#include <cctype>
#include <charconv>
#include <cstddef>
#include <cstdint>
#include <filesystem>
#include <fstream>
#include <new>
#include <string>
#include <string_view>
#include <system_error>
#include <utility>
#include <vector>

#ifdef _WIN32
#  ifndef WIN32_LEAN_AND_MEAN
#    define WIN32_LEAN_AND_MEAN
#  endif
#  ifndef NOMINMAX
#    define NOMINMAX
#  endif
#  include <windows.h>
#endif

namespace vise::mod_package {

inline constexpr std::string_view schema_v1 = "vise.mod.v1";
inline constexpr std::string_view manifest_filename = "vise.mod.json";
inline constexpr std::string_view disabled_directory_name = ".disabled";
inline constexpr std::string_view packages_directory_name = "packages";
inline constexpr std::string_view default_entry = "scripts/main.luau";
inline constexpr std::size_t max_manifest_bytes = 64u * 1024u;
inline constexpr std::size_t max_modshop_files = 64u;
inline constexpr std::size_t max_id_bytes = 64u;
inline constexpr std::size_t max_relative_path_bytes = 512u;
// Per-package caps shared by core and the Luau adapter. A package over either
// limit is invalid as a whole: core must not load natives from a package that
// Luau refuses (or the reverse), and an over-cap package never half-loads.
// Core payload (`scripts/`, `assets/`, `plugins/`, root, other dirs) uses the
// strict tier below; game-asset subsystem dirs (`stream/`, `textures/`,
// `patches/`, `overrides/`, `tables/`) use the asset tier so 3D models, textures and patch
// suites fit cleanly in a single package folder.
inline constexpr std::size_t max_package_files = 256u;
inline constexpr std::uintmax_t max_package_bytes = 32ull * 1024ull * 1024ull;
inline constexpr std::size_t max_package_scan_entries = 1024u;
inline constexpr std::size_t max_package_asset_files = 4096u;
inline constexpr std::uintmax_t max_package_asset_bytes = 2ull * 1024ull * 1024ull * 1024ull;
inline constexpr std::size_t max_package_asset_scan_entries = 16384u;

struct PackageManifest {
    std::string schema;
    std::string id;
    // `name` defaults to the id when the manifest omits it.
    std::string name;
    std::string version;
    std::string entry;
    std::vector<std::string> plugins;
    std::vector<std::string> modshop;
    std::int64_t load_order = 0;
};

enum class ManifestIssue {
    none,
    read_error,
    too_large,
    malformed_json,
    missing_schema,
    unsupported_schema,
    missing_id,
    invalid_id,
    id_mismatch,
    missing_entry,
    invalid_entry,
    invalid_plugin,
    invalid_modshop,
    invalid_load_order,
    package_too_large,
    invalid_field_type,
};

inline const char* manifest_issue_name(ManifestIssue issue) noexcept
{
    switch (issue) {
    case ManifestIssue::none: return "none";
    case ManifestIssue::read_error: return "read_error";
    case ManifestIssue::too_large: return "too_large";
    case ManifestIssue::malformed_json: return "malformed_json";
    case ManifestIssue::missing_schema: return "missing_schema";
    case ManifestIssue::unsupported_schema: return "unsupported_schema";
    case ManifestIssue::missing_id: return "missing_id";
    case ManifestIssue::invalid_id: return "invalid_id";
    case ManifestIssue::id_mismatch: return "id_mismatch";
    case ManifestIssue::missing_entry: return "missing_entry";
    case ManifestIssue::invalid_entry: return "invalid_entry";
    case ManifestIssue::invalid_plugin: return "invalid_plugin";
    case ManifestIssue::invalid_modshop: return "invalid_modshop";
    case ManifestIssue::invalid_load_order: return "invalid_load_order";
    case ManifestIssue::package_too_large: return "package_too_large";
    case ManifestIssue::invalid_field_type: return "invalid_field_type";
    }
    return "unknown";
}

struct ManifestResult {
    bool valid = false;
    PackageManifest manifest;
    ManifestIssue issue = ManifestIssue::none;
    std::string detail;
};

namespace detail {

struct JsonValue {
    enum class Type { null_value, boolean, number, string, array, object };

    Type type = Type::null_value;
    bool boolean = false;
    // String contents, or the raw JSON token for numbers.
    std::string text;
    std::vector<JsonValue> array;
    std::vector<std::pair<std::string, JsonValue>> object;

    // PengVIn: defined below, where the type is complete. Clang otherwise needs a pair of it while it is still open.
    JsonValue() noexcept;
    JsonValue(const JsonValue&);
    JsonValue(JsonValue&&) noexcept;
    JsonValue& operator=(const JsonValue&);
    JsonValue& operator=(JsonValue&&) noexcept;
    ~JsonValue();
};

inline JsonValue::JsonValue() noexcept = default;
inline JsonValue::JsonValue(const JsonValue&) = default;
inline JsonValue::JsonValue(JsonValue&&) noexcept = default;
inline JsonValue& JsonValue::operator=(const JsonValue&) = default;
inline JsonValue& JsonValue::operator=(JsonValue&&) noexcept = default;
inline JsonValue::~JsonValue() = default;

inline bool ascii_alnum(char ch) noexcept
{
    return (ch >= 'a' && ch <= 'z') || (ch >= 'A' && ch <= 'Z') || (ch >= '0' && ch <= '9');
}

inline char ascii_lower_char(char ch) noexcept
{
    return (ch >= 'A' && ch <= 'Z') ? static_cast<char>(ch - 'A' + 'a') : ch;
}

// Strict UTF-8: rejects overlong forms, surrogates and values above U+10FFFF.
// Windows `std::filesystem::path` refuses to build a path from invalid UTF-8
// (it throws), so manifest strings that become paths must pass this first.
inline bool valid_utf8(std::string_view text) noexcept
{
    std::size_t i = 0u;
    while (i < text.size()) {
        const auto lead = static_cast<unsigned char>(text[i]);
        if (lead < 0x80u) {
            ++i;
            continue;
        }
        std::size_t continuation = 0u;
        std::uint32_t code_point = 0u;
        std::uint32_t minimum = 0u;
        if ((lead & 0xE0u) == 0xC0u) {
            continuation = 1u;
            code_point = lead & 0x1Fu;
            minimum = 0x80u;
        } else if ((lead & 0xF0u) == 0xE0u) {
            continuation = 2u;
            code_point = lead & 0x0Fu;
            minimum = 0x800u;
        } else if ((lead & 0xF8u) == 0xF0u) {
            continuation = 3u;
            code_point = lead & 0x07u;
            minimum = 0x10000u;
        } else {
            return false;
        }
        if (i + continuation >= text.size())
            return false;
        for (std::size_t offset = 1u; offset <= continuation; ++offset) {
            const auto next = static_cast<unsigned char>(text[i + offset]);
            if ((next & 0xC0u) != 0x80u)
                return false;
            code_point = (code_point << 6u) | (next & 0x3Fu);
        }
        if (code_point < minimum || code_point > 0x10FFFFu ||
            (code_point >= 0xD800u && code_point <= 0xDFFFu)) {
            return false;
        }
        i += continuation + 1u;
    }
    return true;
}

inline std::string ascii_lower(std::string_view text)
{
    std::string out(text);
    for (char& ch : out)
        ch = ascii_lower_char(ch);
    return out;
}

inline bool equals_ignore_ascii_case(std::string_view lhs, std::string_view rhs) noexcept
{
    if (lhs.size() != rhs.size())
        return false;
    for (std::size_t i = 0; i < lhs.size(); ++i) {
        if (ascii_lower_char(lhs[i]) != ascii_lower_char(rhs[i]))
            return false;
    }
    return true;
}

inline bool ends_with_ignore_ascii_case(std::string_view text, std::string_view suffix) noexcept
{
    return text.size() >= suffix.size() &&
           equals_ignore_ascii_case(text.substr(text.size() - suffix.size()), suffix);
}

inline std::string path_to_utf8(const std::filesystem::path& path)
{
    const auto utf8 = path.u8string();
    std::string text(reinterpret_cast<const char*>(utf8.data()), utf8.size());
#if defined(VISE_OS_WINDOWS) || defined(_WIN32)
    // Manifest/package paths are compared and logged as '/'-separated UTF-8.
    // std::filesystem returns native '\\' separators on Windows.
    for (char& ch : text) {
        if (ch == '\\')
            ch = '/';
    }
#endif
    return text;
}

inline std::filesystem::path path_from_utf8(std::string_view text)
{
    const auto* begin = reinterpret_cast<const char8_t*>(text.data());
    return std::filesystem::path(std::u8string(begin, begin + text.size()));
}

inline char hex_digit(char ch) noexcept
{
    if (ch >= '0' && ch <= '9')
        return static_cast<char>(ch - '0');
    if (ch >= 'a' && ch <= 'f')
        return static_cast<char>(ch - 'a' + 10);
    if (ch >= 'A' && ch <= 'F')
        return static_cast<char>(ch - 'A' + 10);
    return static_cast<char>(-1);
}

inline void append_utf8(std::string& out, std::uint32_t cp)
{
    if (cp <= 0x7Fu) {
        out.push_back(static_cast<char>(cp));
    } else if (cp <= 0x7FFu) {
        out.push_back(static_cast<char>(0xC0u | (cp >> 6u)));
        out.push_back(static_cast<char>(0x80u | (cp & 0x3Fu)));
    } else if (cp <= 0xFFFFu) {
        out.push_back(static_cast<char>(0xE0u | (cp >> 12u)));
        out.push_back(static_cast<char>(0x80u | ((cp >> 6u) & 0x3Fu)));
        out.push_back(static_cast<char>(0x80u | (cp & 0x3Fu)));
    } else {
        out.push_back(static_cast<char>(0xF0u | (cp >> 18u)));
        out.push_back(static_cast<char>(0x80u | ((cp >> 12u) & 0x3Fu)));
        out.push_back(static_cast<char>(0x80u | ((cp >> 6u) & 0x3Fu)));
        out.push_back(static_cast<char>(0x80u | (cp & 0x3Fu)));
    }
}

class JsonReader {
public:
    explicit JsonReader(std::string_view input) noexcept : input_(input) {}

    bool parse(JsonValue& out)
    {
        skip_whitespace();
        if (!parse_value(out, 0))
            return false;
        skip_whitespace();
        if (position_ != input_.size()) {
            fail("unexpected trailing content");
            return false;
        }
        return true;
    }

    const std::string& error() const noexcept { return error_; }

private:
    bool fail(std::string message)
    {
        if (error_.empty()) {
            error_ = "offset " + std::to_string(position_) + ": " + std::move(message);
        }
        return false;
    }

    void skip_whitespace() noexcept
    {
        while (position_ < input_.size()) {
            const char ch = input_[position_];
            if (ch != ' ' && ch != '\t' && ch != '\n' && ch != '\r')
                break;
            ++position_;
        }
    }

    bool consume(char expected)
    {
        if (position_ >= input_.size() || input_[position_] != expected)
            return fail(std::string("expected '") + expected + "'");
        ++position_;
        return true;
    }

    bool parse_value(JsonValue& out, std::size_t depth)
    {
        if (depth > 16u)
            return fail("nesting is too deep");
        if (++values_ > 4096u)
            return fail("too many JSON values");
        if (position_ >= input_.size())
            return fail("unexpected end of input");

        const char ch = input_[position_];
        switch (ch) {
        case '{': return parse_object(out, depth);
        case '[': return parse_array(out, depth);
        case '"':
            out.type = JsonValue::Type::string;
            return parse_string(out.text);
        case 't':
            out.type = JsonValue::Type::boolean;
            out.boolean = true;
            return parse_literal("true");
        case 'f':
            out.type = JsonValue::Type::boolean;
            out.boolean = false;
            return parse_literal("false");
        case 'n':
            out.type = JsonValue::Type::null_value;
            return parse_literal("null");
        default:
            if (ch == '-' || (ch >= '0' && ch <= '9')) {
                out.type = JsonValue::Type::number;
                return parse_number(out.text);
            }
            return fail("unexpected character");
        }
    }

    bool parse_literal(std::string_view literal)
    {
        if (input_.substr(position_, literal.size()) != literal)
            return fail("invalid literal");
        position_ += literal.size();
        return true;
    }

    bool parse_object(JsonValue& out, std::size_t depth)
    {
        out.type = JsonValue::Type::object;
        out.object.clear();
        if (!consume('{'))
            return false;
        skip_whitespace();
        if (position_ < input_.size() && input_[position_] == '}') {
            ++position_;
            return true;
        }
        for (;;) {
            skip_whitespace();
            if (position_ >= input_.size() || input_[position_] != '"')
                return fail("expected an object key");
            std::string key;
            if (!parse_string(key))
                return false;
            for (const auto& member : out.object) {
                if (member.first == key)
                    return fail("duplicate object key '" + key + "'");
            }
            skip_whitespace();
            if (!consume(':'))
                return false;
            skip_whitespace();
            JsonValue value;
            if (!parse_value(value, depth + 1))
                return false;
            out.object.emplace_back(std::move(key), std::move(value));
            skip_whitespace();
            if (position_ < input_.size() && input_[position_] == ',') {
                ++position_;
                continue;
            }
            return consume('}');
        }
    }

    bool parse_array(JsonValue& out, std::size_t depth)
    {
        out.type = JsonValue::Type::array;
        out.array.clear();
        if (!consume('['))
            return false;
        skip_whitespace();
        if (position_ < input_.size() && input_[position_] == ']') {
            ++position_;
            return true;
        }
        for (;;) {
            skip_whitespace();
            JsonValue value;
            if (!parse_value(value, depth + 1))
                return false;
            out.array.push_back(std::move(value));
            skip_whitespace();
            if (position_ < input_.size() && input_[position_] == ',') {
                ++position_;
                continue;
            }
            return consume(']');
        }
    }

    bool parse_string(std::string& out)
    {
        out.clear();
        if (!consume('"'))
            return false;
        while (position_ < input_.size()) {
            const unsigned char ch = static_cast<unsigned char>(input_[position_++]);
            if (ch == '"')
                return true;
            if (ch < 0x20u)
                return fail("unescaped control character in string");
            if (ch != '\\') {
                out.push_back(static_cast<char>(ch));
                continue;
            }
            if (position_ >= input_.size())
                return fail("truncated escape sequence");
            const char escape = input_[position_++];
            switch (escape) {
            case '"': out.push_back('"'); break;
            case '\\': out.push_back('\\'); break;
            case '/': out.push_back('/'); break;
            case 'b': out.push_back('\b'); break;
            case 'f': out.push_back('\f'); break;
            case 'n': out.push_back('\n'); break;
            case 'r': out.push_back('\r'); break;
            case 't': out.push_back('\t'); break;
            case 'u': {
                std::uint32_t cp = 0;
                if (!parse_hex4(cp))
                    return false;
                if (cp >= 0xD800u && cp <= 0xDBFFu) {
                    if (position_ + 1u >= input_.size() || input_[position_] != '\\' ||
                        input_[position_ + 1u] != 'u') {
                        return fail("high surrogate without a low surrogate");
                    }
                    position_ += 2;
                    std::uint32_t low = 0;
                    if (!parse_hex4(low))
                        return false;
                    if (low < 0xDC00u || low > 0xDFFFu)
                        return fail("invalid low surrogate");
                    cp = 0x10000u + ((cp - 0xD800u) << 10u) + (low - 0xDC00u);
                } else if (cp >= 0xDC00u && cp <= 0xDFFFu) {
                    return fail("isolated low surrogate");
                }
                append_utf8(out, cp);
                break;
            }
            default:
                return fail("invalid escape sequence");
            }
        }
        return fail("unterminated string");
    }

    bool parse_hex4(std::uint32_t& out)
    {
        if (position_ + 4u > input_.size())
            return fail("truncated unicode escape");
        out = 0;
        for (int i = 0; i < 4; ++i) {
            const char digit = hex_digit(input_[position_++]);
            if (digit < 0)
                return fail("invalid unicode escape digit");
            out = (out << 4u) | static_cast<std::uint32_t>(digit);
        }
        return true;
    }

    bool parse_number(std::string& out)
    {
        const std::size_t start = position_;
        if (position_ < input_.size() && input_[position_] == '-')
            ++position_;
        if (position_ >= input_.size())
            return fail("truncated number");
        if (input_[position_] == '0') {
            ++position_;
        } else if (input_[position_] >= '1' && input_[position_] <= '9') {
            while (position_ < input_.size() && input_[position_] >= '0' && input_[position_] <= '9')
                ++position_;
        } else {
            return fail("invalid number");
        }
        if (position_ < input_.size() && input_[position_] == '.') {
            ++position_;
            const std::size_t digits = position_;
            while (position_ < input_.size() && input_[position_] >= '0' && input_[position_] <= '9')
                ++position_;
            if (position_ == digits)
                return fail("fraction without digits");
        }
        if (position_ < input_.size() && (input_[position_] == 'e' || input_[position_] == 'E')) {
            ++position_;
            if (position_ < input_.size() && (input_[position_] == '+' || input_[position_] == '-'))
                ++position_;
            const std::size_t digits = position_;
            while (position_ < input_.size() && input_[position_] >= '0' && input_[position_] <= '9')
                ++position_;
            if (position_ == digits)
                return fail("exponent without digits");
        }
        out.assign(input_.substr(start, position_ - start));
        return true;
    }

    std::string_view input_;
    std::size_t position_ = 0;
    std::size_t values_ = 0;
    std::string error_;
};

inline const JsonValue* member(const JsonValue& object, std::string_view name)
{
    for (const auto& entry : object.object) {
        if (entry.first == name)
            return &entry.second;
    }
    return nullptr;
}

} // namespace detail

inline bool is_bridge_plugin_name(std::string_view filename) noexcept
{
    const auto dot = filename.rfind('.');
    if (dot == std::string_view::npos)
        return false;
    const auto extension = filename.substr(dot);
    if (!detail::equals_ignore_ascii_case(extension, ".asi") &&
        !detail::equals_ignore_ascii_case(extension, ".so")) {
        return false;
    }
    std::string stem = detail::ascii_lower(filename.substr(0, dot));
    if (detail::equals_ignore_ascii_case(extension, ".so")) {
        if (!stem.starts_with("lib"))
            return false;
        stem.erase(0, 3);
    }
    return stem == "vise-menu" || stem == "vise-luau" || stem == "vise-vfs" ||
           stem == "vise-mnk";
}

inline bool same_plugin_filename(std::string_view lhs, std::string_view rhs) noexcept
{
#ifdef _WIN32
    return detail::equals_ignore_ascii_case(lhs, rhs);
#else
    return lhs == rhs;
#endif
}

// `[A-Za-z0-9][A-Za-z0-9._-]{0,63}`, not a reserved loader directory or a
// Windows reserved device name.
inline bool valid_package_id(std::string_view id, std::string* reason = nullptr)
{
    const auto reject = [reason](std::string_view why) {
        if (reason)
            *reason = std::string(why);
        return false;
    };
    if (id.empty())
        return reject("id is empty");
    if (id.size() > max_id_bytes)
        return reject("id is longer than 64 bytes");
    if (!detail::ascii_alnum(id.front()))
        return reject("id must start with an ASCII letter or digit");
    for (const char ch : id) {
        if (!detail::ascii_alnum(ch) && ch != '.' && ch != '_' && ch != '-')
            return reject("id may only contain ASCII letters, digits, '.', '_' and '-'");
    }
    const auto lower = detail::ascii_lower(id);
    if (lower == "lib" || lower == "examples" || lower == ".data" || lower == ".disabled")
        return reject("id is reserved");
    // `vise.storage` derives `<scripts_dir>/.data/<id>.json` from the id. These
    // are the same stem rules storage applies, so an accepted package always
    // gets working storage instead of silently losing it at runtime.
    if (id.back() == '.')
        return reject("id must not end with '.'");
    if (id.find("..") != std::string_view::npos)
        return reject("id must not contain '..'");
    const auto dot = lower.find('.');
    const auto stem = lower.substr(0, dot);
    if (stem == "con" || stem == "prn" || stem == "aux" || stem == "nul" ||
        (stem.size() == 4 && (stem.starts_with("com") || stem.starts_with("lpt")) &&
         stem[3] >= '1' && stem[3] <= '9')) {
        return reject("id is a Windows reserved device name");
    }
    return true;
}

// A package-relative file path: '/' separators, no absolute root, no drive
// letter, no empty/"."/".." component, and the required extension.
inline bool valid_relative_file(std::string_view rel, std::string_view extension,
                                std::string* reason = nullptr)
{
    const auto reject = [reason](std::string_view why) {
        if (reason)
            *reason = std::string(why);
        return false;
    };
    if (rel.empty())
        return reject("path is empty");
    if (rel.size() > max_relative_path_bytes)
        return reject("path is longer than 512 bytes");
    if (!detail::valid_utf8(rel))
        return reject("path must be valid UTF-8");
    if (rel.front() == '/')
        return reject("path must be relative");
    if (rel.find('\\') != std::string_view::npos)
        return reject("path must use '/' separators");
    if (rel.find('\0') != std::string_view::npos)
        return reject("path contains a NUL byte");
    if (rel.size() >= 2u && detail::ascii_alnum(rel[0]) && rel[1] == ':')
        return reject("path must not contain a drive letter");
    if (rel.back() == '/')
        return reject("path must name a file");
    std::size_t start = 0;
    while (start <= rel.size()) {
        const auto slash = rel.find('/', start);
        const auto component = rel.substr(
            start, slash == std::string_view::npos ? std::string_view::npos : slash - start);
        if (component.empty())
            return reject("path contains an empty component");
        if (component == "." || component == "..")
            return reject("path must not contain '.' or '..' components");
        if (slash == std::string_view::npos)
            break;
        start = slash + 1u;
    }
    if (!detail::ends_with_ignore_ascii_case(rel, extension) ||
        rel.size() <= extension.size()) {
        return reject("path must end with '" + std::string(extension) + "'");
    }
    return true;
}

inline bool valid_entry_path(std::string_view rel, std::string* reason = nullptr)
{
    return valid_relative_file(rel, ".luau", reason);
}

inline bool regular_non_link_file(const std::filesystem::path& path, std::string& reason)
{
    std::error_code ec;
    const auto status = std::filesystem::symlink_status(path, ec);
    if (ec) {
        reason = "cannot inspect '" + detail::path_to_utf8(path) + "': " + ec.message();
        return false;
    }
    if (std::filesystem::is_symlink(status)) {
        reason = "'" + detail::path_to_utf8(path) + "' must not be a symbolic link";
        return false;
    }
    if (!std::filesystem::is_regular_file(status)) {
        reason = "'" + detail::path_to_utf8(path) + "' is not a regular file";
        return false;
    }
    return true;
}

inline bool path_is_within(const std::filesystem::path& child,
                           const std::filesystem::path& root)
{
    auto child_text = detail::path_to_utf8(child);
    auto root_text = detail::path_to_utf8(root);
#if defined(VISE_OS_WINDOWS) || defined(_WIN32)
    child_text = detail::ascii_lower(child_text);
    root_text = detail::ascii_lower(root_text);
#endif
    if (root_text.empty())
        return false;
    if (root_text.back() != '/')
        root_text.push_back('/');
    return child_text.size() > root_text.size() &&
           child_text.compare(0, root_text.size(), root_text) == 0;
}

// The one package-root rule shared by core (scan, native load, asset roots) and
// the Luau adapter (discovery, assets): `packages/` is the sibling of the
// configured scripts directory, so `scripts_dir=custom/scripts` scans
// `<runner>/custom/packages`. The default `scripts_dir=scripts` keeps
// `<runner>/packages`. `scripts_dir` may be relative to `runner_root` or
// already absolute.
inline std::filesystem::path packages_root_for_scripts(
    const std::filesystem::path& runner_root, std::string_view scripts_dir);

// WingVIn (Windows): the folder players put everything into, for VISE's data folder `data_dir`. That is
// `<mods>/.pengvin/data/<id>`, and the mods folder itself is the one place for plugins, scripts, textures and packages.
// Empty for any other layout.
inline std::filesystem::path wingvin_mods_folder(const std::filesystem::path& data_dir)
{
#ifdef _WIN32
    const auto data = (data_dir.has_filename() ? data_dir : data_dir.parent_path()).parent_path();
    if (data.filename() == "data" && data.parent_path().filename() == ".pengvin")
        return data.parent_path().parent_path();
#else
    (void)data_dir;
#endif
    return {};
}

// `<data_dir>/packages`, or the mods folder's.
inline std::filesystem::path packages_in(const std::filesystem::path& data_dir)
{
    const auto mods = wingvin_mods_folder(data_dir);
    return (mods.empty() ? data_dir : mods) / packages_directory_name;
}

// `<data_dir>/mods/<name>`, or the mods folder's own `<name>`.
inline std::filesystem::path loose_folder(const std::filesystem::path& data_dir, std::string_view name)
{
    const auto mods = wingvin_mods_folder(data_dir);
    return (mods.empty() ? data_dir / "mods" : mods) / detail::path_from_utf8(name);
}

inline std::filesystem::path packages_root_for_scripts(
    const std::filesystem::path& runner_root, std::string_view scripts_dir)
{
    std::filesystem::path scripts = detail::path_from_utf8(scripts_dir);
    if (!scripts.is_absolute())
        scripts = runner_root / scripts;
    scripts = scripts.lexically_normal();
    // `lexically_normal` keeps a trailing separator, which makes `parent_path`
    // point at the directory itself instead of its parent.
    if (!scripts.has_filename() && scripts.has_parent_path())
        scripts = scripts.parent_path();
    const auto base = scripts.parent_path();
    if (base.empty())
        return runner_root / detail::path_from_utf8(packages_directory_name);
    return packages_in(base);
}

// Resolves symlinks in parent components and requires the result to stay under
// the package root.
inline bool contained_regular_file(const std::filesystem::path& path,
                                   const std::filesystem::path& package_root,
                                   std::string& reason)
{
    if (!regular_non_link_file(path, reason))
        return false;
    std::error_code ec;
    const auto canonical_root = std::filesystem::weakly_canonical(package_root, ec);
    if (ec) {
        reason = "cannot resolve package root '" + detail::path_to_utf8(package_root) +
                 "': " + ec.message();
        return false;
    }
    const auto canonical_file = std::filesystem::weakly_canonical(path, ec);
    if (ec) {
        reason = "cannot resolve '" + detail::path_to_utf8(path) + "': " + ec.message();
        return false;
    }
    if (!path_is_within(canonical_file, canonical_root)) {
        reason = "'" + detail::path_to_utf8(path) + "' escapes the package directory";
        return false;
    }
    return true;
}

inline bool is_link_or_reparse_point(const std::filesystem::path& path)
{
    std::error_code ec;
    const auto status = std::filesystem::symlink_status(path, ec);
    if (!ec && std::filesystem::is_symlink(status))
        return true;
#ifdef _WIN32
    const auto attributes = GetFileAttributesW(path.c_str());
    return attributes != INVALID_FILE_ATTRIBUTES &&
           (attributes & FILE_ATTRIBUTE_REPARSE_POINT) != 0;
#else
    return false;
#endif
}

// A declared native file may be absent: packages are allowed to ship optional
// natives (the entry stays loadable, and the loader logs one warning and skips
// it). The manifest still has to prove the path cannot escape, and an existing
// file must be a plain regular file.
inline bool contained_declared_file(const std::filesystem::path& path,
                                    const std::filesystem::path& package_root,
                                    std::string& reason)
{
    std::error_code ec;
    const auto status = std::filesystem::symlink_status(path, ec);
    const bool missing = ec == std::errc::no_such_file_or_directory ||
                         (!ec && status.type() == std::filesystem::file_type::not_found);
    if (ec && !missing) {
        reason = "cannot inspect '" + detail::path_to_utf8(path) + "': " + ec.message();
        return false;
    }
    if (!missing) {
        if (std::filesystem::is_symlink(status)) {
            reason = "'" + detail::path_to_utf8(path) + "' must not be a symbolic link";
            return false;
        }
        if (!std::filesystem::is_regular_file(status)) {
            reason = "'" + detail::path_to_utf8(path) + "' is not a regular file";
            return false;
        }
    }
    const auto canonical_root = std::filesystem::weakly_canonical(package_root, ec);
    if (ec) {
        reason = "cannot resolve package root '" + detail::path_to_utf8(package_root) +
                 "': " + ec.message();
        return false;
    }
    const auto canonical_file = std::filesystem::weakly_canonical(path, ec);
    if (ec) {
        reason = "cannot resolve '" + detail::path_to_utf8(path) + "': " + ec.message();
        return false;
    }
    if (!path_is_within(canonical_file, canonical_root)) {
        reason = "'" + detail::path_to_utf8(path) + "' escapes the package directory";
        return false;
    }
    return true;
}

inline bool is_asset_subsystem_dir(std::string_view name) noexcept
{
    return detail::equals_ignore_ascii_case(name, "stream") ||
           detail::equals_ignore_ascii_case(name, "textures") ||
           detail::equals_ignore_ascii_case(name, "patches") ||
           detail::equals_ignore_ascii_case(name, "overrides") ||
           detail::equals_ignore_ascii_case(name, "tables");
}

// Enforces two-tier caps for one package: strict caps on core payload
// (`scripts/`, `assets/`, `plugins/`, root, other dirs) and higher caps on
// top-level game-asset subsystem directories (`stream/`, `textures/`,
// `patches/`, `overrides/`, `tables/`). Symlinks and reparse points are never followed or
// counted. `directories`, when set, receives the package root and every real
// directory the walk visited (omitting asset subsystem directories when
// `include_asset_dirs` is false), with the mtime already known from that walk.
inline bool package_within_caps(
    const std::filesystem::path& package_root, std::string& reason,
    std::vector<std::pair<std::filesystem::path, std::filesystem::file_time_type>>* directories =
        nullptr,
    bool include_asset_dirs = true)
{
    if (directories)
        directories->clear();
    std::error_code root_ec;
    if (directories) {
        const auto root_mtime = std::filesystem::last_write_time(package_root, root_ec);
        if (!root_ec)
            directories->emplace_back(package_root, root_mtime);
    }
    std::error_code ec;
    std::filesystem::recursive_directory_iterator it(
        package_root, std::filesystem::directory_options::skip_permission_denied, ec), end;
    if (ec) {
        reason = "the package directory cannot be read: " + ec.message();
        return false;
    }
    std::size_t core_files = 0u;
    std::uintmax_t core_bytes = 0u;
    std::size_t core_scanned = 0u;
    std::size_t asset_files = 0u;
    std::uintmax_t asset_bytes = 0u;
    std::size_t asset_scanned = 0u;
    bool in_asset_dir = false;
    for (; it != end; it.increment(ec)) {
        if (ec) {
            reason = "the package directory cannot be read: " + ec.message();
            return false;
        }
        if (it.depth() == 0)
            in_asset_dir = false;
        std::error_code status_ec;
        const auto status = it->symlink_status(status_ec);
        if (status_ec) {
            reason = "a package entry cannot be read: " + status_ec.message();
            return false;
        }
        // symlink_status names symlinks, and MSVC names mount points as
        // file_type::junction. Other NT reparse tags still need the attribute.
        bool reparse = std::filesystem::is_symlink(status);
#if defined(_MSC_VER)
        if (!reparse && status.type() == std::filesystem::file_type::junction)
            reparse = true;
#endif
#ifdef _WIN32
        if (!reparse) {
            const auto attributes = GetFileAttributesW(it->path().c_str());
            reparse = attributes != INVALID_FILE_ATTRIBUTES &&
                      (attributes & FILE_ATTRIBUTE_REPARSE_POINT) != 0;
        }
#endif
        if (it.depth() == 0 && !reparse && std::filesystem::is_directory(status) &&
            is_asset_subsystem_dir(detail::path_to_utf8(it->path().filename()))) {
            in_asset_dir = true;
        }
        if (in_asset_dir) {
            if (++asset_scanned > max_package_asset_scan_entries) {
                reason = "the package asset directories have more than " +
                         std::to_string(max_package_asset_scan_entries) + " entries";
                return false;
            }
        } else {
            if (++core_scanned > max_package_scan_entries) {
                reason = "the package has more than " + std::to_string(max_package_scan_entries) +
                         " entries";
                return false;
            }
        }
        if (reparse) {
            std::error_code follow_ec;
            if (std::filesystem::is_directory(it->status(follow_ec)) && !follow_ec)
                it.disable_recursion_pending();
            continue;
        }
        if (directories && std::filesystem::is_directory(status) &&
            (include_asset_dirs || !in_asset_dir)) {
            std::error_code time_ec;
            const auto mtime = it->last_write_time(time_ec);
            if (!time_ec)
                directories->emplace_back(it->path(), mtime);
        }
        if (!std::filesystem::is_regular_file(status))
            continue;
        const std::uintmax_t size = it->file_size(status_ec);
        if (status_ec) {
            reason = "a package file's size cannot be read: " + status_ec.message();
            return false;
        }
        if (in_asset_dir) {
            if (++asset_files > max_package_asset_files) {
                reason = "the package asset directories have more than " +
                         std::to_string(max_package_asset_files) + " files";
                return false;
            }
            if (size > max_package_asset_bytes - asset_bytes) {
                reason = "the package asset directories are over " +
                         std::to_string(max_package_asset_bytes) + " bytes";
                return false;
            }
            asset_bytes += size;
        } else {
            if (++core_files > max_package_files) {
                reason = "the package has more than " + std::to_string(max_package_files) + " files";
                return false;
            }
            if (size > max_package_bytes - core_bytes) {
                reason = "the package is over " + std::to_string(max_package_bytes) + " bytes";
                return false;
            }
            core_bytes += size;
        }
    }
    // A failed increment can still land on `end`, so the loop condition alone
    // cannot tell a complete walk from one that stopped early.
    if (ec) {
        reason = "the package directory cannot be read: " + ec.message();
        return false;
    }
    return true;
}

inline ManifestResult make_issue(ManifestIssue issue, std::string detail,
                                 PackageManifest manifest = {})
{
    ManifestResult result;
    result.manifest = manifest;
    result.issue = issue;
    result.detail = std::move(detail);
    return result;
}

inline ManifestResult parse_manifest(std::string_view json)
{
    detail::JsonValue root;
    detail::JsonReader reader(json);
    if (!reader.parse(root)) {
        return make_issue(ManifestIssue::malformed_json, reader.error());
    }
    if (root.type != detail::JsonValue::Type::object) {
        return make_issue(ManifestIssue::malformed_json, "manifest root must be a JSON object");
    }

    PackageManifest manifest{};

    if (const auto* schema = detail::member(root, "schema"); schema != nullptr) {
        if (schema->type != detail::JsonValue::Type::string)
            return make_issue(ManifestIssue::invalid_field_type, "schema must be a string");
        manifest.schema = schema->text;
    } else {
        return make_issue(ManifestIssue::missing_schema, "manifest is missing 'schema'");
    }
    if (manifest.schema != schema_v1) {
        return make_issue(ManifestIssue::unsupported_schema,
                          "unsupported schema '" + manifest.schema + "' (expected '" +
                              std::string(schema_v1) + "')",
                          manifest);
    }

    if (const auto* id = detail::member(root, "id"); id != nullptr) {
        if (id->type != detail::JsonValue::Type::string)
            return make_issue(ManifestIssue::invalid_field_type, "id must be a string");
        manifest.id = id->text;
    } else {
        return make_issue(ManifestIssue::missing_id, "manifest is missing 'id'",
                          manifest);
    }
    std::string id_reason;
    if (!valid_package_id(manifest.id, &id_reason)) {
        return make_issue(ManifestIssue::invalid_id,
                          "id '" + manifest.id + "' is invalid: " + id_reason,
                          manifest);
    }

    if (const auto* name = detail::member(root, "name"); name != nullptr) {
        if (name->type != detail::JsonValue::Type::string)
            return make_issue(ManifestIssue::invalid_field_type, "name must be a string",
                              manifest);
        manifest.name = name->text;
    } else {
        manifest.name = manifest.id;
    }

    if (const auto* version = detail::member(root, "version"); version != nullptr) {
        if (version->type != detail::JsonValue::Type::string)
            return make_issue(ManifestIssue::invalid_field_type, "version must be a string",
                              manifest);
        manifest.version = version->text;
    }

    if (const auto* entry = detail::member(root, "entry"); entry != nullptr) {
        if (entry->type != detail::JsonValue::Type::string)
            return make_issue(ManifestIssue::invalid_field_type, "entry must be a string",
                              manifest);
        manifest.entry = entry->text;
        std::string entry_reason;
        if (!valid_entry_path(manifest.entry, &entry_reason)) {
            return make_issue(ManifestIssue::invalid_entry,
                              "entry '" + manifest.entry + "' is invalid: " + entry_reason,
                              manifest);
        }
    }

    if (const auto* plugins = detail::member(root, "plugins"); plugins != nullptr) {
        if (plugins->type != detail::JsonValue::Type::array) {
            return make_issue(ManifestIssue::invalid_field_type, "plugins must be an array",
                              manifest);
        }
        for (const auto& item : plugins->array) {
            if (item.type != detail::JsonValue::Type::string) {
                return make_issue(ManifestIssue::invalid_plugin,
                                  "plugins entries must be strings", manifest);
            }
            std::string plugin_reason;
            if (!valid_relative_file(item.text, ".asi", &plugin_reason) &&
                !valid_relative_file(item.text, ".so", &plugin_reason)) {
                return make_issue(ManifestIssue::invalid_plugin,
                                  "plugin '" + item.text + "' is invalid: " + plugin_reason,
                                  manifest);
            }
            const auto slash = item.text.rfind('/');
            const auto filename = slash == std::string::npos ? item.text :
                                                               item.text.substr(slash + 1u);
            if (is_bridge_plugin_name(filename)) {
                return make_issue(ManifestIssue::invalid_plugin,
                                  "plugin '" + item.text +
                                      "' uses a reserved bridge name; bridges load only from the "
                                      "flat plugins directory",
                                  manifest);
            }
            for (const auto& existing : manifest.plugins) {
                if (same_plugin_filename(existing, item.text)) {
                    return make_issue(ManifestIssue::invalid_plugin,
                                      "plugin '" + item.text + "' is listed more than once",
                                      manifest);
                }
            }
            manifest.plugins.push_back(item.text);
        }
    }

    if (const auto* modshop = detail::member(root, "modshop"); modshop != nullptr) {
        if (modshop->type != detail::JsonValue::Type::array) {
            return make_issue(ManifestIssue::invalid_field_type, "modshop must be an array",
                              manifest);
        }
        if (modshop->array.size() > max_modshop_files) {
            return make_issue(ManifestIssue::invalid_modshop,
                              "modshop lists more than " + std::to_string(max_modshop_files) +
                                  " files",
                              manifest);
        }
        for (const auto& item : modshop->array) {
            if (item.type != detail::JsonValue::Type::string) {
                return make_issue(ManifestIssue::invalid_modshop,
                                  "modshop entries must be strings", manifest);
            }
            std::string modshop_reason;
            if (!valid_relative_file(item.text, ".modshop.json", &modshop_reason)) {
                return make_issue(ManifestIssue::invalid_modshop,
                                  "modshop '" + item.text + "' is invalid: " + modshop_reason,
                                  manifest);
            }
            for (const auto& existing : manifest.modshop) {
                if (same_plugin_filename(existing, item.text)) {
                    return make_issue(ManifestIssue::invalid_modshop,
                                      "modshop '" + item.text + "' is listed more than once",
                                      manifest);
                }
            }
            manifest.modshop.push_back(item.text);
        }
    }

    if (const auto* order = detail::member(root, "load_order"); order != nullptr) {
        if (order->type != detail::JsonValue::Type::number)
            return make_issue(ManifestIssue::invalid_load_order,
                              "load_order must be an integer", manifest);
        const auto& text = order->text;
        std::int64_t value = 0;
        const auto parsed = std::from_chars(text.data(), text.data() + text.size(), value);
        if (parsed.ec != std::errc{} || parsed.ptr != text.data() + text.size()) {
            return make_issue(ManifestIssue::invalid_load_order,
                              "load_order must be an integer", manifest);
        }
        if (value < -1000000 || value > 1000000) {
            return make_issue(ManifestIssue::invalid_load_order,
                              "load_order is outside -1000000..1000000", manifest);
        }
        manifest.load_order = value;
    }

    ManifestResult result;
    result.valid = true;
    result.manifest = manifest;
    return result;
}

inline ManifestResult load_manifest_file(const std::filesystem::path& manifest_path)
{
    std::error_code ec;
    const auto status = std::filesystem::symlink_status(manifest_path, ec);
    if (ec) {
        return make_issue(ManifestIssue::read_error,
                          "cannot inspect manifest '" + detail::path_to_utf8(manifest_path) +
                              "': " + ec.message());
    }
    if (std::filesystem::is_symlink(status)) {
        return make_issue(ManifestIssue::read_error,
                          "manifest '" + detail::path_to_utf8(manifest_path) +
                              "' must not be a symbolic link");
    }
    if (!std::filesystem::is_regular_file(status)) {
        return make_issue(ManifestIssue::read_error,
                          "manifest '" + detail::path_to_utf8(manifest_path) +
                              "' is not a regular file");
    }

    std::ifstream input(manifest_path, std::ios::binary);
    if (!input) {
        return make_issue(ManifestIssue::read_error,
                          "cannot open manifest '" + detail::path_to_utf8(manifest_path) + "'");
    }
    std::string text;
    char buffer[4096];
    while (input) {
        input.read(buffer, sizeof(buffer));
        const auto count = static_cast<std::size_t>(input.gcount());
        if (count == 0u)
            break;
        if (text.size() + count > max_manifest_bytes) {
            return make_issue(ManifestIssue::too_large,
                              "manifest '" + detail::path_to_utf8(manifest_path) +
                                  "' is larger than " + std::to_string(max_manifest_bytes) +
                                  " bytes");
        }
        text.append(buffer, count);
    }
    if (input.bad()) {
        return make_issue(ManifestIssue::read_error,
                          "failed while reading manifest '" +
                              detail::path_to_utf8(manifest_path) + "'");
    }
    // Windows editors (Notepad) commonly save JSON as UTF-8 with a BOM. JSON
    // itself does not allow one, so strip it instead of failing the manifest.
    if (text.size() >= 3u && static_cast<unsigned char>(text[0]) == 0xEFu &&
        static_cast<unsigned char>(text[1]) == 0xBBu &&
        static_cast<unsigned char>(text[2]) == 0xBFu) {
        text.erase(0u, 3u);
    }
    return parse_manifest(text);
}

inline ManifestResult validate_manifest_for_folder(const PackageManifest& manifest,
                                                   std::string_view folder_name)
{
    ManifestResult result;
    result.manifest = manifest;
    if (manifest.id != folder_name) {
        result.issue = ManifestIssue::id_mismatch;
        result.detail = "id '" + manifest.id + "' does not match package folder '" +
                        std::string(folder_name) + "'";
        return result;
    }
    result.valid = true;
    return result;
}

// Reads, parses and fully validates `packages/<id>/vise.mod.json`, including
// the folder-name identity rule, the entry file, declared-plugin containment
// and the shared per-package file/byte caps. Declared plugins may be absent;
// native loading logs one warning and skips a missing file.
inline ManifestResult load_package_manifest(const std::filesystem::path& package_root)
{
    // Accept the documented `packages/<id>/` form as well as iterator roots:
    // a trailing separator leaves `filename()` empty.
    std::filesystem::path root = package_root;
    while (!root.has_filename() && root.has_parent_path() && root != root.parent_path())
        root = root.parent_path();

    auto result = load_manifest_file(root / detail::path_from_utf8(manifest_filename));
    const auto folder_name = detail::path_to_utf8(root.filename());
    if (!result.valid) {
        result.detail = "package '" + folder_name + "': " + result.detail;
        return result;
    }

    auto identity = validate_manifest_for_folder(result.manifest, folder_name);
    if (!identity.valid) {
        identity.detail = "package '" + folder_name + "': " + identity.detail;
        return identity;
    }

    std::string file_reason;
    if (!result.manifest.entry.empty()) {
        const auto entry_path = root / detail::path_from_utf8(result.manifest.entry);
        if (!contained_regular_file(entry_path, root, file_reason)) {
            return make_issue(ManifestIssue::invalid_entry,
                              "package '" + folder_name + "': entry '" +
                                  result.manifest.entry + "' is invalid: " + file_reason,
                              std::move(result.manifest));
        }
    }
    for (const auto& plugin : result.manifest.plugins) {
        const auto plugin_path = root / detail::path_from_utf8(plugin);
        if (!contained_declared_file(plugin_path, root, file_reason)) {
            return make_issue(ManifestIssue::invalid_plugin,
                              "package '" + folder_name + "': plugin '" + plugin +
                                  "' is invalid: " + file_reason,
                              std::move(result.manifest));
        }
    }
    for (const auto& modshop_rel : result.manifest.modshop) {
        const auto modshop_path = root / detail::path_from_utf8(modshop_rel);
        if (is_link_or_reparse_point(modshop_path)) {
            return make_issue(ManifestIssue::invalid_modshop,
                              "package '" + folder_name + "': modshop '" + modshop_rel +
                                  "' must not be a symbolic link or reparse point",
                              std::move(result.manifest));
        }
        if (!contained_regular_file(modshop_path, root, file_reason)) {
            return make_issue(ManifestIssue::invalid_modshop,
                              "package '" + folder_name + "': modshop '" + modshop_rel +
                                  "' is invalid: " + file_reason,
                              std::move(result.manifest));
        }
    }
    if (!package_within_caps(root, file_reason)) {
        return make_issue(ManifestIssue::package_too_large,
                          "package '" + folder_name + "': " + file_reason,
                          std::move(result.manifest));
    }

    result.valid = true;
    return result;
}

struct PackageEntry {
    std::string id;
    std::filesystem::path root;
    bool disabled = false;
    bool valid = false;
    PackageManifest manifest;
    std::string error;
};

// Returns `<entry.root>/<subdir>` when `entry` is a valid active package and
// `subdir` is a real, non-symlink/reparse-point directory contained within
// `entry.root`; otherwise returns an empty path.
inline std::filesystem::path package_subdir_if_valid(const PackageEntry& entry,
                                                     std::string_view subdir)
{
    if (!entry.valid || entry.disabled || entry.root.empty() || subdir.empty())
        return {};
    if (!detail::valid_utf8(subdir) || subdir.front() == '.' ||
        subdir.find('/') != std::string_view::npos ||
        subdir.find('\\') != std::string_view::npos ||
        subdir.find(':') != std::string_view::npos ||
        subdir.find('\0') != std::string_view::npos) {
        return {};
    }
    if (is_link_or_reparse_point(entry.root))
        return {};
    const auto candidate = entry.root / detail::path_from_utf8(subdir);
    if (is_link_or_reparse_point(candidate))
        return {};
    std::error_code ec;
    const auto status = std::filesystem::symlink_status(candidate, ec);
    if (ec || std::filesystem::is_symlink(status) || !std::filesystem::is_directory(status))
        return {};
    const auto canonical_root = std::filesystem::weakly_canonical(entry.root, ec);
    if (ec || canonical_root.empty())
        return {};
    const auto canonical_candidate = std::filesystem::weakly_canonical(candidate, ec);
    if (ec || canonical_candidate.empty() || !path_is_within(canonical_candidate, canonical_root))
        return {};
    return candidate;
}

struct PackageScan {
    // Valid active packages, sorted by (load_order, id, path).
    std::vector<PackageEntry> active;
    // Valid disabled packages, sorted by (load_order, id, path). Never loaded.
    std::vector<PackageEntry> disabled;
    // One entry per package that is skipped and logged. Includes stale
    // `.disabled` copies of an active package.
    std::vector<PackageEntry> invalid;
    // Symlinked/reparse-point package directories, skipped before parsing.
    std::vector<std::filesystem::path> skipped_links;
    // Set when the `packages` root itself is a symlink/reparse point. The scan
    // is then empty; hosts log this once instead of following the root.
    std::string root_error;
};

inline bool directory_exists(const std::filesystem::path& path)
{
    std::error_code ec;
    return std::filesystem::is_directory(path, ec) && !ec;
}

inline bool manifest_present(const std::filesystem::path& root)
{
    std::error_code ec;
    const auto path = root / detail::path_from_utf8(manifest_filename);
    return std::filesystem::exists(path, ec) && !ec;
}

inline PackageEntry scan_entry(const std::filesystem::path& root, bool disabled)
{
    PackageEntry entry{};
    entry.root = root;
    entry.disabled = disabled;
    entry.id = detail::path_to_utf8(root.filename());
    try {
        auto manifest = load_package_manifest(root);
        entry.manifest = std::move(manifest.manifest);
        if (manifest.valid) {
            entry.valid = true;
            entry.id = entry.manifest.id;
        } else {
            entry.error = manifest.detail.empty() ? manifest_issue_name(manifest.issue) :
                                                    manifest.detail;
        }
    } catch (const std::system_error& error) {
        // Windows path construction refuses invalid UTF-8 with an exception.
        // One malformed package must not take down the scan or the worker.
        entry.error = "package path is not valid UTF-8: " + std::string(error.what());
    } catch (const std::bad_alloc&) {
        entry.error = "out of memory while validating the package";
    }
    return entry;
}

inline bool package_order_less(const PackageEntry& lhs, const PackageEntry& rhs)
{
    if (lhs.manifest.load_order != rhs.manifest.load_order)
        return lhs.manifest.load_order < rhs.manifest.load_order;
    if (lhs.id != rhs.id)
        return lhs.id < rhs.id;
    return detail::path_to_utf8(lhs.root) < detail::path_to_utf8(rhs.root);
}

inline PackageScan scan_packages(const std::filesystem::path& packages_root)
{
    PackageScan scan{};
    // The root is fixed under the runner root and is never followed. A
    // symlink/junction/reparse-point root could load native code from outside
    // the runner; hosts log `root_error` once and ignore the directory.
    if (is_link_or_reparse_point(packages_root)) {
        scan.root_error = "the packages root '" + detail::path_to_utf8(packages_root) +
                          "' is a symbolic link or reparse point; not followed";
        return scan;
    }
    if (!directory_exists(packages_root))
        return scan;

    std::error_code ec;
    std::vector<std::filesystem::path> disabled_roots;
    for (std::filesystem::directory_iterator it(packages_root, ec), end; !ec && it != end;
         it.increment(ec)) {
        const auto path = it->path();
        const auto name = detail::path_to_utf8(path.filename());
        if (is_link_or_reparse_point(path)) {
            scan.skipped_links.push_back(path);
            continue;
        }
        std::error_code status_ec;
        const auto status = std::filesystem::symlink_status(path, status_ec);
        if (status_ec || !std::filesystem::is_directory(status))
            continue;
        if (name == disabled_directory_name) {
            for (std::filesystem::directory_iterator dit(path, status_ec), dend;
                 !status_ec && dit != dend; dit.increment(status_ec)) {
                const auto child = dit->path();
                if (is_link_or_reparse_point(child)) {
                    scan.skipped_links.push_back(child);
                    continue;
                }
                std::error_code child_ec;
                const auto child_status = std::filesystem::symlink_status(child, child_ec);
                if (child_ec || !std::filesystem::is_directory(child_status))
                    continue;
                if (manifest_present(child))
                    disabled_roots.push_back(child);
            }
            continue;
        }
        if (!name.empty() && name.front() == '.')
            continue;
        if (manifest_present(path))
            scan.active.push_back(scan_entry(path, false));
    }
    ec.clear();

    for (const auto& root : disabled_roots)
        scan.disabled.push_back(scan_entry(root, true));

    std::sort(scan.active.begin(), scan.active.end(), package_order_less);
    std::sort(scan.disabled.begin(), scan.disabled.end(), package_order_less);

    std::vector<PackageEntry> active;
    active.reserve(scan.active.size());
    for (auto& entry : scan.active) {
        if (entry.valid)
            active.push_back(std::move(entry));
        else
            scan.invalid.push_back(std::move(entry));
    }
    scan.active = std::move(active);

    std::vector<PackageEntry> disabled;
    disabled.reserve(scan.disabled.size());
    for (auto& entry : scan.disabled) {
        if (!entry.valid) {
            scan.invalid.push_back(std::move(entry));
            continue;
        }
        const bool shadowed = std::any_of(
            scan.active.begin(), scan.active.end(),
            [&entry](const PackageEntry& active) { return active.valid && active.id == entry.id; });
        if (shadowed) {
            entry.valid = false;
            entry.error = "disabled copy of package '" + entry.id +
                          "' is shadowed by the active package; ignored";
            scan.invalid.push_back(std::move(entry));
            continue;
        }
        disabled.push_back(std::move(entry));
    }
    scan.disabled = std::move(disabled);

    std::sort(scan.invalid.begin(), scan.invalid.end(), [](const PackageEntry& lhs,
                                                          const PackageEntry& rhs) {
        return detail::path_to_utf8(lhs.root) < detail::path_to_utf8(rhs.root);
    });
    return scan;
}

struct PackagePluginRef {
    std::string package_id;
    std::int64_t load_order = 0;
    std::string relative_path;
    std::filesystem::path path;
};

// Active package plugins across all packages, ordered by
// (load_order, package id, package-relative path).
inline std::vector<PackagePluginRef> package_plugin_load_list(const PackageScan& scan)
{
    std::vector<PackagePluginRef> plugins;
    for (const auto& entry : scan.active) {
        if (!entry.valid)
            continue;
        for (const auto& relative : entry.manifest.plugins) {
            PackagePluginRef ref{};
            ref.package_id = entry.id;
            ref.load_order = entry.manifest.load_order;
            ref.relative_path = relative;
            ref.path = entry.root / detail::path_from_utf8(relative);
            plugins.push_back(std::move(ref));
        }
    }
    std::sort(plugins.begin(), plugins.end(), [](const PackagePluginRef& lhs,
                                                 const PackagePluginRef& rhs) {
        if (lhs.load_order != rhs.load_order)
            return lhs.load_order < rhs.load_order;
        if (lhs.package_id != rhs.package_id)
            return lhs.package_id < rhs.package_id;
        return lhs.relative_path < rhs.relative_path;
    });
    return plugins;
}

struct DeclaredPackagePlugin {
    std::string package_id;
    std::string filename;
    std::filesystem::path path;
};

// Declared native files of active packages. Core uses the filenames to keep a
// package main copy from loading twice when a flat plugins/<name> copy exists.
inline std::vector<DeclaredPackagePlugin> declared_package_plugins(const PackageScan& scan)
{
    std::vector<DeclaredPackagePlugin> plugins;
    for (const auto& ref : package_plugin_load_list(scan)) {
        const auto slash = ref.relative_path.rfind('/');
        DeclaredPackagePlugin declared{};
        declared.package_id = ref.package_id;
        declared.filename = slash == std::string::npos ? ref.relative_path :
                                                        ref.relative_path.substr(slash + 1u);
        declared.path = ref.path;
        plugins.push_back(std::move(declared));
    }
    return plugins;
}

struct PackageModshopRef {
    std::string package_id;
    std::int64_t load_order = 0;
    std::string relative_path;
    std::filesystem::path path;
};

// Active package declarative modshop files across all packages, ordered by
// (load_order, package id, package-relative path).
inline std::vector<PackageModshopRef> package_modshop_load_list(const PackageScan& scan)
{
    std::vector<PackageModshopRef> files;
    for (const auto& entry : scan.active) {
        if (!entry.valid)
            continue;
        for (const auto& relative : entry.manifest.modshop) {
            PackageModshopRef ref{};
            ref.package_id = entry.id;
            ref.load_order = entry.manifest.load_order;
            ref.relative_path = relative;
            ref.path = entry.root / detail::path_from_utf8(relative);
            files.push_back(std::move(ref));
        }
    }
    std::sort(files.begin(), files.end(), [](const PackageModshopRef& lhs,
                                             const PackageModshopRef& rhs) {
        if (lhs.load_order != rhs.load_order)
            return lhs.load_order < rhs.load_order;
        if (lhs.package_id != rhs.package_id)
            return lhs.package_id < rhs.package_id;
        return lhs.relative_path < rhs.relative_path;
    });
    return files;
}

} // namespace vise::mod_package
