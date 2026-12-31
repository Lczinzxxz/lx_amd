#pragma once

// XML tuning preset registry (mods/patches/<mod>/preset.json).
// Players toggle presets from vise-menu; this header discovers manifests,
// applies radio-group exclusion, and persists overrides atomically.

#include <algorithm>
#include <cctype>
#include <cstdint>
#include <filesystem>
#include <fstream>
#include <map>
#include <string>
#include <string_view>
#include <system_error>
#include <utility>
#include <vector>

#if defined(_WIN32)
#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#ifndef NOMINMAX
#define NOMINMAX
#endif
#include <windows.h>
#endif

namespace vise_vfs::xml_presets {

inline constexpr std::string_view kManifestSchema = "vise.xml_preset.v1";
inline constexpr std::string_view kStateSchema = "vise.xml_preset_state.v1";
inline constexpr std::uintmax_t kMaxManifestBytes = 64u * 1024u;
inline constexpr std::size_t kMaxDepth = 8u;
inline constexpr const char* kStateFileName = ".vise_presets.json";

struct PresetRoot {
    std::string prefix;
    std::filesystem::path dir;
};

struct PresetManifest {
    std::string id;
    std::string title;
    std::string description;
    std::string group;
    bool default_enabled = true;
    bool enabled = true;
    std::string mod_relative;
    std::vector<std::string> patch_files;
};

namespace detail {

struct JsonValue {
    enum class Type { Null, Bool, Number, String, Array, Object };
    Type type = Type::Null;
    bool boolean = false;
    std::string text;
    std::vector<JsonValue> array;
    std::vector<std::pair<std::string, JsonValue>> object;

    // PengVIn: defined below, where the type is complete (Clang needs pair<..., JsonValue> complete).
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

inline constexpr std::size_t kMaxJsonDepth = 8u;

[[nodiscard]] inline bool contains_control(std::string_view text) noexcept {
    for (const unsigned char ch : text) {
        if (ch < 0x20u || ch == 0x7Fu) {
            return true;
        }
    }
    return false;
}

[[nodiscard]] inline bool is_slug(std::string_view text) noexcept {
    if (text.empty() || text.size() > 64u) {
        return false;
    }
    const unsigned char first = static_cast<unsigned char>(text.front());
    const bool first_ok = (first >= 'a' && first <= 'z') || (first >= '0' && first <= '9');
    if (!first_ok) {
        return false;
    }
    for (const unsigned char ch : text) {
        const bool ok = (ch >= 'a' && ch <= 'z') || (ch >= '0' && ch <= '9') || ch == '-' || ch == '_';
        if (!ok) {
            return false;
        }
    }
    return true;
}

[[nodiscard]] inline std::string path_to_utf8(const std::filesystem::path& path) {
    const std::u8string u8 = path.generic_u8string();
    return std::string(reinterpret_cast<const char*>(u8.data()), u8.size());
}

[[nodiscard]] inline const JsonValue* find_field(const JsonValue& object, std::string_view key) noexcept {
    if (object.type != JsonValue::Type::Object) {
        return nullptr;
    }
    for (const auto& entry : object.object) {
        if (entry.first == key) {
            return &entry.second;
        }
    }
    return nullptr;
}

struct JsonParser {
    std::string_view input;
    std::size_t index = 0u;
    std::string error;

    [[nodiscard]] bool fail(const char* message) {
        error = message;
        return false;
    }

    void skip_ws() {
        while (index < input.size()) {
            const unsigned char ch = static_cast<unsigned char>(input[index]);
            if (ch != ' ' && ch != '\t' && ch != '\n' && ch != '\r') {
                break;
            }
            ++index;
        }
    }

    [[nodiscard]] bool parse_value(JsonValue& out, std::size_t depth) {
        skip_ws();
        if (index >= input.size()) {
            return fail("unexpected end of input");
        }
        const char ch = input[index];
        if (ch == '{') {
            return parse_object(out, depth);
        }
        if (ch == '[') {
            return parse_array(out, depth);
        }
        if (ch == '"') {
            return parse_string(out);
        }
        if (ch == 't' || ch == 'f') {
            return parse_bool(out);
        }
        if (ch == 'n') {
            return parse_null(out);
        }
        if (ch == '-' || (ch >= '0' && ch <= '9')) {
            return parse_number(out);
        }
        return fail("invalid value");
    }

    [[nodiscard]] bool parse_object(JsonValue& out, std::size_t depth) {
        if (depth >= kMaxJsonDepth) {
            return fail("object nesting exceeds limit");
        }
        ++index;
        out = JsonValue{};
        out.type = JsonValue::Type::Object;
        skip_ws();
        if (index < input.size() && input[index] == '}') {
            ++index;
            return true;
        }
        while (index < input.size()) {
            JsonValue key;
            if (!parse_string(key)) {
                return false;
            }
            for (const auto& existing : out.object) {
                if (existing.first == key.text) {
                    return fail("duplicate object key");
                }
            }
            skip_ws();
            if (index >= input.size() || input[index] != ':') {
                return fail("expected ':' after object key");
            }
            ++index;
            JsonValue child;
            if (!parse_value(child, depth + 1u)) {
                return false;
            }
            out.object.emplace_back(std::move(key.text), std::move(child));
            skip_ws();
            if (index >= input.size()) {
                return fail("unterminated object");
            }
            if (input[index] == ',') {
                ++index;
                skip_ws();
                continue;
            }
            if (input[index] == '}') {
                ++index;
                return true;
            }
            return fail("expected ',' or '}' in object");
        }
        return fail("unterminated object");
    }

    [[nodiscard]] bool parse_array(JsonValue& out, std::size_t depth) {
        if (depth >= kMaxJsonDepth) {
            return fail("array nesting exceeds limit");
        }
        ++index;
        out = JsonValue{};
        out.type = JsonValue::Type::Array;
        skip_ws();
        if (index < input.size() && input[index] == ']') {
            ++index;
            return true;
        }
        while (index < input.size()) {
            if (out.array.size() >= 256u) {
                return fail("array exceeds limit");
            }
            JsonValue child;
            if (!parse_value(child, depth + 1u)) {
                return false;
            }
            out.array.push_back(std::move(child));
            skip_ws();
            if (index >= input.size()) {
                return fail("unterminated array");
            }
            if (input[index] == ',') {
                ++index;
                skip_ws();
                continue;
            }
            if (input[index] == ']') {
                ++index;
                return true;
            }
            return fail("expected ',' or ']' in array");
        }
        return fail("unterminated array");
    }

    [[nodiscard]] bool parse_string(JsonValue& out) {
        if (index >= input.size() || input[index] != '"') {
            return fail("expected string");
        }
        ++index;
        out = JsonValue{};
        out.type = JsonValue::Type::String;
        while (index < input.size()) {
            const unsigned char ch = static_cast<unsigned char>(input[index]);
            if (ch == '"') {
                ++index;
                return true;
            }
            if (ch == '\\') {
                ++index;
                if (index >= input.size()) {
                    return fail("unterminated escape");
                }
                const char esc = input[index++];
                char decoded = '\0';
                switch (esc) {
                case '"':
                case '\\':
                case '/':
                    decoded = esc;
                    break;
                case 'b':
                    decoded = '\b';
                    break;
                case 'f':
                    decoded = '\f';
                    break;
                case 'n':
                    decoded = '\n';
                    break;
                case 'r':
                    decoded = '\r';
                    break;
                case 't':
                    decoded = '\t';
                    break;
                case 'u': {
                    if (index + 4u > input.size()) {
                        return fail("short unicode escape");
                    }
                    unsigned code = 0u;
                    for (int nibble = 0; nibble < 4; ++nibble) {
                        const unsigned char hex = static_cast<unsigned char>(input[index++]);
                        code <<= 4u;
                        if (hex >= '0' && hex <= '9') {
                            code += static_cast<unsigned>(hex - '0');
                        } else if (hex >= 'a' && hex <= 'f') {
                            code += static_cast<unsigned>(hex - 'a' + 10);
                        } else if (hex >= 'A' && hex <= 'F') {
                            code += static_cast<unsigned>(hex - 'A' + 10);
                        } else {
                            return fail("bad unicode escape");
                        }
                    }
                    if (code < 0x20u || code == 0x7Fu || code > 0x7Fu) {
                        // Preset strings are ASCII. Non-ASCII and controls are rejected.
                        if (code >= 0x80u && code <= 0x7FFu) {
                            out.text.push_back(static_cast<char>(0xC0u | (code >> 6u)));
                            out.text.push_back(static_cast<char>(0x80u | (code & 0x3Fu)));
                            continue;
                        }
                        return fail("unsupported unicode escape");
                    }
                    decoded = static_cast<char>(code);
                    break;
                }
                default:
                    return fail("invalid escape");
                }
                out.text.push_back(decoded);
                continue;
            }
            if (ch < 0x20u) {
                return fail("raw control character in string");
            }
            out.text.push_back(static_cast<char>(ch));
            ++index;
        }
        return fail("unterminated string");
    }

    [[nodiscard]] bool parse_bool(JsonValue& out) {
        if (input.substr(index, 4u) == "true") {
            index += 4u;
            out = JsonValue{};
            out.type = JsonValue::Type::Bool;
            out.boolean = true;
            return true;
        }
        if (input.substr(index, 5u) == "false") {
            index += 5u;
            out = JsonValue{};
            out.type = JsonValue::Type::Bool;
            out.boolean = false;
            return true;
        }
        return fail("invalid boolean");
    }

    [[nodiscard]] bool parse_null(JsonValue& out) {
        if (input.substr(index, 4u) != "null") {
            return fail("invalid null");
        }
        index += 4u;
        out = JsonValue{};
        out.type = JsonValue::Type::Null;
        return true;
    }

    [[nodiscard]] bool parse_number(JsonValue& out) {
        const std::size_t start = index;
        if (input[index] == '-') {
            ++index;
        }
        if (index >= input.size() || input[index] < '0' || input[index] > '9') {
            return fail("invalid number");
        }
        if (input[index] == '0') {
            ++index;
        } else {
            while (index < input.size() && input[index] >= '0' && input[index] <= '9') {
                ++index;
            }
        }
        if (index < input.size() && input[index] == '.') {
            ++index;
            if (index >= input.size() || input[index] < '0' || input[index] > '9') {
                return fail("invalid number");
            }
            while (index < input.size() && input[index] >= '0' && input[index] <= '9') {
                ++index;
            }
        }
        if (index < input.size() && (input[index] == 'e' || input[index] == 'E')) {
            ++index;
            if (index < input.size() && (input[index] == '+' || input[index] == '-')) {
                ++index;
            }
            if (index >= input.size() || input[index] < '0' || input[index] > '9') {
                return fail("invalid number");
            }
            while (index < input.size() && input[index] >= '0' && input[index] <= '9') {
                ++index;
            }
        }
        out = JsonValue{};
        out.type = JsonValue::Type::Number;
        out.text.assign(input.data() + start, index - start);
        return true;
    }
};

[[nodiscard]] inline bool parse_json(std::string_view text, JsonValue& out, std::string& error) {
    JsonParser parser;
    parser.input = text;
    if (!text.empty() && static_cast<unsigned char>(text.front()) == 0xEFu) {
        if (text.size() >= 3u && static_cast<unsigned char>(text[1]) == 0xBBu &&
            static_cast<unsigned char>(text[2]) == 0xBFu) {
            parser.index = 3u;
        }
    }
    if (!parser.parse_value(out, 0u)) {
        error = parser.error.empty() ? "parse failed" : parser.error;
        return false;
    }
    parser.skip_ws();
    if (parser.index != text.size()) {
        error = "trailing data";
        return false;
    }
    return true;
}

[[nodiscard]] inline bool valid_patch_filename(std::string_view name) noexcept {
    if (name.empty() || name.size() > 180u || contains_control(name)) {
        return false;
    }
    if (name.find('/') != std::string_view::npos || name.find('\\') != std::string_view::npos ||
        name.find(':') != std::string_view::npos) {
        return false;
    }
    if (name == "." || name == ".." || name.find("..") != std::string_view::npos) {
        return false;
    }
    constexpr std::string_view kSuffix = ".vpatch.json";
    if (name.size() <= kSuffix.size()) {
        return false;
    }
    const std::string_view tail = name.substr(name.size() - kSuffix.size());
    for (std::size_t i = 0u; i < kSuffix.size(); ++i) {
        const unsigned char got = static_cast<unsigned char>(tail[i]);
        const unsigned char exp = static_cast<unsigned char>(kSuffix[i]);
        const auto lower = static_cast<unsigned char>(std::tolower(got));
        if (lower != exp) {
            return false;
        }
    }
    return true;
}

[[nodiscard]] inline std::string normalize_rel(std::string_view rel) {
    std::string out;
    out.reserve(rel.size());
    for (const unsigned char ch : rel) {
        if (ch == '\\') {
            out.push_back('/');
        } else {
            out.push_back(static_cast<char>(ch));
        }
    }
    while (!out.empty() && out.front() == '/') {
        out.erase(out.begin());
    }
    if (out.size() >= 2u && out[0] == '.' && out[1] == '/') {
        out.erase(0u, 2u);
    }
    return out;
}

[[nodiscard]] inline std::string normalize_prefix(std::string_view prefix) {
    std::string out = normalize_rel(prefix);
    while (!out.empty() && out.back() == '/') {
        out.pop_back();
    }
    return out;
}

[[nodiscard]] inline std::string join_prefix(std::string_view prefix, std::string_view rel) {
    if (rel == ".") {
        rel = {};
    }
    if (prefix.empty()) {
        return std::string(rel);
    }
    if (rel.empty()) {
        return std::string(prefix);
    }
    std::string out;
    out.reserve(prefix.size() + 1u + rel.size());
    out.append(prefix);
    out.push_back('/');
    out.append(rel);
    return out;
}

[[nodiscard]] inline bool rel_has_dotdot_or_control(std::string_view rel) noexcept {
    if (rel.empty() || contains_control(rel)) {
        return true;
    }
    std::size_t start = 0u;
    while (start <= rel.size()) {
        const std::size_t slash = rel.find('/', start);
        const std::size_t end = slash == std::string_view::npos ? rel.size() : slash;
        const std::string_view seg = rel.substr(start, end - start);
        if (seg.empty() || seg == "." || seg == "..") {
            return true;
        }
        if (slash == std::string_view::npos) {
            break;
        }
        start = slash + 1u;
    }
    return false;
}

inline void append_json_string(std::string& out, std::string_view text) {
    out.push_back('"');
    for (const unsigned char ch : text) {
        switch (ch) {
        case '"':
            out += "\\\"";
            break;
        case '\\':
            out += "\\\\";
            break;
        case '\b':
            out += "\\b";
            break;
        case '\f':
            out += "\\f";
            break;
        case '\n':
            out += "\\n";
            break;
        case '\r':
            out += "\\r";
            break;
        case '\t':
            out += "\\t";
            break;
        default:
            if (ch < 0x20u) {
                constexpr char kHex[] = "0123456789abcdef";
                out += "\\u00";
                out.push_back(kHex[ch >> 4u]);
                out.push_back(kHex[ch & 0x0Fu]);
            } else {
                out.push_back(static_cast<char>(ch));
            }
            break;
        }
    }
    out.push_back('"');
}

[[nodiscard]] inline bool read_limited(const std::filesystem::path& path, std::string& raw, std::string& error) {
    std::error_code ec;
    if (std::filesystem::is_symlink(path, ec) && !ec) {
        error = "symlink rejected";
        return false;
    }
    ec.clear();
    const auto size = std::filesystem::file_size(path, ec);
    if (ec) {
        error = "unreadable file";
        return false;
    }
    if (size > kMaxManifestBytes) {
        error = "file exceeds 64 KiB";
        return false;
    }
    std::ifstream in(path, std::ios::binary);
    if (!in.is_open()) {
        error = "open failed";
        return false;
    }
    raw.assign(static_cast<std::size_t>(size), '\0');
    if (size > 0u) {
        in.read(raw.data(), static_cast<std::streamsize>(size));
        if (in.gcount() != static_cast<std::streamsize>(size)) {
            error = "short read";
            raw.clear();
            return false;
        }
    }
    return true;
}

[[nodiscard]] inline bool manifest_from_json(const JsonValue& root,
                                             const std::string& mod_relative,
                                             PresetManifest& preset,
                                             std::string& error) {
    if (root.type != JsonValue::Type::Object) {
        error = "manifest is not an object";
        return false;
    }
    const JsonValue* schema = find_field(root, "schema");
    if (schema == nullptr || schema->type != JsonValue::Type::String || schema->text != kManifestSchema) {
        error = "wrong schema";
        return false;
    }
    const JsonValue* id = find_field(root, "id");
    if (id == nullptr || id->type != JsonValue::Type::String || !is_slug(id->text)) {
        error = "invalid id";
        return false;
    }
    const JsonValue* title = find_field(root, "title");
    if (title == nullptr || title->type != JsonValue::Type::String || title->text.empty() ||
        title->text.size() > 255u || contains_control(title->text)) {
        error = "invalid title";
        return false;
    }
    std::string description;
    if (const JsonValue* desc = find_field(root, "description")) {
        if (desc->type != JsonValue::Type::String || desc->text.size() > 1024u || contains_control(desc->text)) {
            error = "invalid description";
            return false;
        }
        description = desc->text;
    }
    std::string group;
    if (const JsonValue* group_field = find_field(root, "group")) {
        if (group_field->type != JsonValue::Type::String ||
            (!group_field->text.empty() && !is_slug(group_field->text))) {
            error = "invalid group";
            return false;
        }
        group = group_field->text;
    }
    bool default_enabled = true;
    if (const JsonValue* flag = find_field(root, "default_enabled")) {
        if (flag->type != JsonValue::Type::Bool) {
            error = "invalid default_enabled";
            return false;
        }
        default_enabled = flag->boolean;
    }
    const JsonValue* patches = find_field(root, "patches");
    if (patches == nullptr || patches->type != JsonValue::Type::Array || patches->array.empty()) {
        error = "invalid patches";
        return false;
    }
    std::vector<std::string> files;
    files.reserve(patches->array.size());
    for (const JsonValue& item : patches->array) {
        if (item.type != JsonValue::Type::String || !valid_patch_filename(item.text)) {
            error = "invalid patch filename";
            return false;
        }
        if (std::find(files.begin(), files.end(), item.text) != files.end()) {
            error = "duplicate patch filename";
            return false;
        }
        files.push_back(item.text);
    }
    preset = PresetManifest{};
    preset.id = id->text;
    preset.title = title->text;
    preset.description = std::move(description);
    preset.group = std::move(group);
    preset.default_enabled = default_enabled;
    preset.enabled = default_enabled;
    preset.mod_relative = mod_relative;
    preset.patch_files = std::move(files);
    return true;
}

inline void collect_manifests(const std::filesystem::path& dir,
                              std::vector<std::filesystem::path>& found,
                              std::size_t depth) {
    if (depth > kMaxDepth) {
        return;
    }
    std::error_code ec;
    if (!std::filesystem::is_directory(dir, ec) || ec) {
        return;
    }
    std::error_code link_ec;
    if (std::filesystem::is_symlink(dir, link_ec) && !link_ec) {
        return;
    }
    std::filesystem::directory_iterator it(dir, std::filesystem::directory_options::skip_permission_denied, ec);
    const std::filesystem::directory_iterator end{};
    for (; !ec && it != end; it.increment(ec)) {
        const std::filesystem::directory_entry& entry = *it;
        std::error_code entry_ec;
        if (entry.is_symlink(entry_ec) && !entry_ec) {
            continue;
        }
        if (entry.is_directory(entry_ec) && !entry_ec) {
            const std::string name = path_to_utf8(entry.path().filename());
            if (!name.empty() && name.front() == '.') {
                continue;
            }
            collect_manifests(entry.path(), found, depth + 1u);
            continue;
        }
        entry_ec.clear();
        if (!entry.is_regular_file(entry_ec) || entry_ec) {
            continue;
        }
        if (entry.path().filename() != "preset.json") {
            continue;
        }
        found.push_back(entry.path());
    }
}

[[nodiscard]] inline bool replace_file(const std::filesystem::path& tmp, const std::filesystem::path& dest) {
#if defined(_WIN32)
    if (MoveFileExW(tmp.c_str(), dest.c_str(), MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH) != 0) {
        return true;
    }
    return false;
#else
    std::error_code ec;
    std::filesystem::rename(tmp, dest, ec);
    if (!ec) {
        return true;
    }
    std::filesystem::remove(dest, ec);
    std::filesystem::rename(tmp, dest, ec);
    return !ec;
#endif
}

inline void enforce_radio_groups(std::vector<PresetManifest>& presets,
                                 const std::map<std::string, bool>& explicit_on) {
    std::map<std::string, std::vector<std::size_t>> groups;
    for (std::size_t i = 0u; i < presets.size(); ++i) {
        if (!presets[i].group.empty() && presets[i].enabled) {
            groups[presets[i].group].push_back(i);
        }
    }
    for (auto& entry : groups) {
        std::vector<std::size_t>& indexes = entry.second;
        if (indexes.size() < 2u) {
            continue;
        }
        std::size_t keep = indexes.front();
        bool saw_explicit = false;
        for (const std::size_t index : indexes) {
            const auto found = explicit_on.find(presets[index].id);
            if (found != explicit_on.end() && found->second) {
                if (!saw_explicit || presets[index].id < presets[keep].id) {
                    keep = index;
                    saw_explicit = true;
                }
            }
        }
        if (!saw_explicit) {
            for (const std::size_t index : indexes) {
                if (presets[index].id < presets[keep].id) {
                    keep = index;
                }
            }
        }
        for (const std::size_t index : indexes) {
            presets[index].enabled = index == keep;
        }
    }
}

} // namespace detail

class PresetRegistry {
public:
    // Discover preset.json under mods_root and optional extra_roots (e.g.
    // `@pkg/<id>/patches`), then overlay mods/.vise_presets.json.
    // A bad manifest is skipped. Returns false only when mods_root is a symlink
    // or neither mods_root nor any extra_root exists as a directory.
    bool scan(const std::filesystem::path& mods_root,
              const std::vector<PresetRoot>& extra_roots = {}) {
        presets_.clear();
        last_error_.clear();
        std::error_code ec;
        if (std::filesystem::is_symlink(mods_root, ec) && !ec) {
            last_error_ = "mods root symlink rejected";
            return false;
        }
        ec.clear();
        const bool mods_is_dir = std::filesystem::is_directory(mods_root, ec) && !ec;
        if (!mods_is_dir && extra_roots.empty()) {
            last_error_ = "mods root is not a directory";
            return false;
        }

        auto scan_root_dir = [&](const std::filesystem::path& root_dir, const std::string& prefix) {
            std::vector<std::filesystem::path> files;
            detail::collect_manifests(root_dir, files, 0u);
            std::sort(files.begin(), files.end());

            for (const std::filesystem::path& path : files) {
                std::error_code rel_ec;
                const std::filesystem::path rel = std::filesystem::relative(path, root_dir, rel_ec);
                if (rel_ec) {
                    last_error_ = "relative path failed";
                    continue;
                }
                const std::string rel_utf8 = detail::path_to_utf8(rel);
                if (detail::rel_has_dotdot_or_control(rel_utf8)) {
                    last_error_ = "rejected manifest path";
                    continue;
                }
                const std::filesystem::path parent = rel.parent_path();
                const std::string parent_utf8 = detail::path_to_utf8(parent);
                const std::string mod_relative = detail::join_prefix(prefix, parent_utf8);

                std::string raw;
                std::string error;
                if (!detail::read_limited(path, raw, error)) {
                    last_error_ = error;
                    continue;
                }
                detail::JsonValue root;
                if (!detail::parse_json(raw, root, error)) {
                    last_error_ = error.empty() ? "malformed JSON" : error;
                    continue;
                }
                PresetManifest preset;
                if (!detail::manifest_from_json(root, mod_relative, preset, error)) {
                    last_error_ = error;
                    continue;
                }
                bool duplicate = false;
                for (const PresetManifest& existing : presets_) {
                    if (existing.id == preset.id) {
                        duplicate = true;
                        break;
                    }
                }
                if (duplicate) {
                    last_error_ = "duplicate preset id";
                    continue;
                }
                presets_.push_back(std::move(preset));
            }
        };

        bool any_root = false;
        if (mods_is_dir) {
            any_root = true;
            scan_root_dir(mods_root, {});
        }
        for (const PresetRoot& extra : extra_roots) {
            std::error_code extra_ec;
            if (extra.dir.empty()) {
                continue;
            }
            if (std::filesystem::is_symlink(extra.dir, extra_ec) && !extra_ec) {
                last_error_ = "extra preset root symlink rejected";
                continue;
            }
            extra_ec.clear();
            if (!std::filesystem::is_directory(extra.dir, extra_ec) || extra_ec) {
                continue;
            }
            const std::string norm_prefix = detail::normalize_prefix(extra.prefix);
            if (!norm_prefix.empty() && detail::rel_has_dotdot_or_control(norm_prefix)) {
                last_error_ = "rejected preset prefix";
                continue;
            }
            any_root = true;
            scan_root_dir(extra.dir, norm_prefix);
        }
        if (!any_root) {
            last_error_ = "mods root is not a directory";
            return false;
        }

        std::map<std::string, bool> overrides;
        std::map<std::string, bool> explicit_on;
        if (mods_is_dir) {
            load_state(mods_root, overrides);
        }
        for (PresetManifest& preset : presets_) {
            const auto it = overrides.find(preset.id);
            if (it != overrides.end()) {
                preset.enabled = it->second;
                if (it->second) {
                    explicit_on.emplace(preset.id, true);
                }
            }
        }
        detail::enforce_radio_groups(presets_, explicit_on);
        return true;
    }

    // Standalone .vpatch.json files that no preset lists stay enabled.
    // A file listed by a preset is enabled when that preset is enabled.
    [[nodiscard]] bool is_patch_file_enabled(std::string_view rel_utf8_path) const {
        const std::string normalized = detail::normalize_rel(rel_utf8_path);
        if (detail::rel_has_dotdot_or_control(normalized)) {
            return false;
        }
        bool owned = false;
        bool enabled = false;
        for (const PresetManifest& preset : presets_) {
            for (const std::string& file : preset.patch_files) {
                std::string full = preset.mod_relative;
                if (!full.empty()) {
                    full.push_back('/');
                }
                full += file;
                if (full == normalized) {
                    owned = true;
                    if (preset.enabled) {
                        enabled = true;
                    }
                }
            }
        }
        if (!owned) {
            return true;
        }
        return enabled;
    }

    // Enable or disable one preset. Enabling a radio-group member turns the rest off.
    bool toggle_preset(std::string_view id, bool enabled) {
        PresetManifest* target = nullptr;
        for (PresetManifest& preset : presets_) {
            if (preset.id == id) {
                target = &preset;
                break;
            }
        }
        if (target == nullptr) {
            last_error_ = "unknown preset";
            return false;
        }
        target->enabled = enabled;
        if (enabled && !target->group.empty()) {
            for (PresetManifest& preset : presets_) {
                if (&preset != target && preset.group == target->group) {
                    preset.enabled = false;
                }
            }
        }
        last_error_.clear();
        return true;
    }

    // Write mods/.vise_presets.json via a sibling .tmp file and replace.
    // Creates `mods_root` on demand so package-only installs can persist preset toggles.
    bool save_state(const std::filesystem::path& mods_root) const {
        if (mods_root.empty()) {
            return false;
        }
        std::error_code ec;
        if (std::filesystem::is_symlink(mods_root, ec) && !ec) {
            return false;
        }
        ec.clear();
        if (!std::filesystem::exists(mods_root, ec) || ec) {
            ec.clear();
            std::filesystem::create_directories(mods_root, ec);
            if (ec) {
                return false;
            }
        }
        ec.clear();
        if (!std::filesystem::is_directory(mods_root, ec) || ec) {
            return false;
        }
        std::string body;
        body.reserve(256u + presets_.size() * 32u);
        body += "{\"schema\":\"";
        body += kStateSchema;
        body += "\",\"enabled\":{";
        std::vector<const PresetManifest*> ordered;
        ordered.reserve(presets_.size());
        for (const PresetManifest& preset : presets_) {
            ordered.push_back(&preset);
        }
        std::sort(ordered.begin(), ordered.end(), [](const PresetManifest* a, const PresetManifest* b) {
            return a->id < b->id;
        });
        for (std::size_t i = 0u; i < ordered.size(); ++i) {
            if (i != 0u) {
                body.push_back(',');
            }
            detail::append_json_string(body, ordered[i]->id);
            body += ordered[i]->enabled ? ":true" : ":false";
        }
        body += "}}";

        const std::filesystem::path dest = mods_root / kStateFileName;
        const std::filesystem::path tmp = mods_root / (std::string(kStateFileName) + ".tmp");
        {
            std::ofstream out(tmp, std::ios::binary | std::ios::trunc);
            if (!out.is_open()) {
                return false;
            }
            out.write(body.data(), static_cast<std::streamsize>(body.size()));
            if (!out.good()) {
                out.close();
                std::filesystem::remove(tmp, ec);
                return false;
            }
            out.flush();
            if (!out.good()) {
                out.close();
                std::filesystem::remove(tmp, ec);
                return false;
            }
        }
        if (!detail::replace_file(tmp, dest)) {
            std::filesystem::remove(tmp, ec);
            return false;
        }
        std::filesystem::remove(tmp, ec);
        return true;
    }

    [[nodiscard]] const std::vector<PresetManifest>& presets() const noexcept {
        return presets_;
    }

    [[nodiscard]] const std::string& last_error() const noexcept {
        return last_error_;
    }

private:
    void load_state(const std::filesystem::path& mods_root, std::map<std::string, bool>& overrides) {
        const std::filesystem::path path = mods_root / kStateFileName;
        std::error_code ec;
        if (!std::filesystem::is_regular_file(path, ec) || ec) {
            return;
        }
        std::string raw;
        std::string error;
        if (!detail::read_limited(path, raw, error)) {
            last_error_ = error;
            return;
        }
        detail::JsonValue root;
        if (!detail::parse_json(raw, root, error)) {
            last_error_ = error.empty() ? "malformed state" : error;
            return;
        }
        if (root.type != detail::JsonValue::Type::Object) {
            last_error_ = "state is not an object";
            return;
        }
        const detail::JsonValue* schema = detail::find_field(root, "schema");
        if (schema == nullptr || schema->type != detail::JsonValue::Type::String || schema->text != kStateSchema) {
            last_error_ = "wrong state schema";
            return;
        }
        const detail::JsonValue* enabled = detail::find_field(root, "enabled");
        if (enabled == nullptr || enabled->type != detail::JsonValue::Type::Object) {
            last_error_ = "state missing enabled";
            return;
        }
        for (const auto& entry : enabled->object) {
            if (!detail::is_slug(entry.first) || entry.second.type != detail::JsonValue::Type::Bool) {
                continue;
            }
            overrides[entry.first] = entry.second.boolean;
        }
    }

    std::vector<PresetManifest> presets_{};
    std::string last_error_{};
};

} // namespace vise_vfs::xml_presets
