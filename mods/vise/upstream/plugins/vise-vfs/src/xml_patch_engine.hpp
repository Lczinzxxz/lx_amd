#pragma once

// Declarative layered XML/meta patch engine (.vpatch.json, schema vise.xml_patch.v1).
// Header-only, C++20, no third-party dependencies.

#include "vfs_index.hpp"

#include <algorithm>
#include <cctype>
#include <charconv>
#include <cmath>
#include <cstddef>
#include <cstdint>
#include <limits>
#include <map>
#include <string>
#include <string_view>
#include <utility>
#include <vector>

namespace vise_vfs::xml_patch {

inline constexpr std::size_t kMaxDocumentBytes = 16u * 1024u * 1024u;
inline constexpr std::size_t kMaxOpsPerPatch = 4096u;
inline constexpr std::size_t kMaxXmlDepth = 128u;
inline constexpr std::size_t kMaxJsonDepth = 64u;
inline constexpr std::size_t kMaxXmlNodes = 262144u;
inline constexpr std::size_t kMaxAttrsPerElement = 256u;
inline constexpr char kSchemaId[] = "vise.xml_patch.v1";

struct PatchOp {
    std::string op;
    std::string path;
    std::string attr;
    std::string value;
    std::string xml;
    std::string mask;
    std::string dedupe_text;
    std::string dedupe_child;
    std::string dedupe_value;
    std::string match_child;
    std::string match_value;
    double factor = 1.0;
    double delta = 0.0;
    double min_value = 0.0;
    double max_value = 0.0;
    bool has_attr = false;
    bool has_value = false;
    bool has_factor = false;
    bool has_delta = false;
    bool has_min = false;
    bool has_max = false;
    bool has_dedupe_text = false;
    bool has_xml = false;
    bool has_mask = false;
};

struct PatchDocument {
    std::string schema;
    std::string mod;
    int priority = 0;
    std::string target;
    std::string source_path;
    std::vector<PatchOp> ops;
};

struct ConflictEntry {
    std::string target;
    std::string path;
    std::string field;
    std::string mod_a;
    std::string mod_b;
    std::string detail;
};

struct ApplyReport {
    std::size_t applied_ops = 0u;
    std::size_t skipped_ops = 0u;
    std::vector<std::string> missing_targets;
    std::vector<std::string> warnings;
    std::vector<std::string> errors;
    std::vector<ConflictEntry> conflicts;
};

struct ApplyResult {
    bool ok = false;
    std::string xml;
    ApplyReport report;
};

[[nodiscard]] inline std::string format_report_summary(const ApplyReport& report) {
    std::string out;
    out.reserve(256u + report.conflicts.size() * 64u);
    out += "xml_patch: applied=";
    out += std::to_string(report.applied_ops);
    out += " skipped=";
    out += std::to_string(report.skipped_ops);
    out += " missing=";
    out += std::to_string(report.missing_targets.size());
    out += " warnings=";
    out += std::to_string(report.warnings.size());
    out += " errors=";
    out += std::to_string(report.errors.size());
    out += " conflicts=";
    out += std::to_string(report.conflicts.size());
    for (const ConflictEntry& conflict : report.conflicts) {
        out += "\nconflict: ";
        out += conflict.mod_a;
        out += " vs ";
        out += conflict.mod_b;
        out += " field ";
        out += conflict.field;
        out += " path ";
        out += conflict.path;
        if (!conflict.detail.empty()) {
            out += " (";
            out += conflict.detail;
            out += ')';
        }
    }
    return out;
}

inline void sort_patches(std::vector<PatchDocument>& patches) {
    std::sort(patches.begin(), patches.end(), [](const PatchDocument& a, const PatchDocument& b) {
        if (a.priority != b.priority) {
            return a.priority < b.priority;
        }
        if (a.mod != b.mod) {
            return a.mod < b.mod;
        }
        return a.source_path < b.source_path;
    });
}

namespace detail {

enum class NodeKind : std::uint8_t { Element, Text, Comment, CData, Pi, Misc };

struct XmlAttr {
    std::string name;
    std::string value;
    char quote = '"';
};

struct XmlNode {
    NodeKind kind = NodeKind::Element;
    std::string name;
    std::string text;
    std::vector<XmlAttr> attrs;
    std::vector<XmlNode> children;
    bool self_closing = false;
    bool space_before_end = false;
    std::uint64_t id = 0u;
};

struct Seg {
    enum class Pred : std::uint8_t { None, Child, Attr, Text, Index };
    std::string tag;
    Pred pred = Pred::None;
    std::string key;
    std::string value;
    std::size_t index = 0u;
};

struct JsonValue {
    enum class Type : std::uint8_t { Null, Bool, Number, String, Array, Object };
    Type type = Type::Null;
    bool bool_value = false;
    double number = 0.0;
    bool number_is_int = false;
    long long int_value = 0;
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

inline bool is_xml_ws(unsigned char c) noexcept {
    return c == ' ' || c == '\t' || c == '\n' || c == '\r';
}

inline std::string_view trim_ws(std::string_view text) noexcept {
    while (!text.empty() && is_xml_ws(static_cast<unsigned char>(text.front()))) {
        text.remove_prefix(1u);
    }
    while (!text.empty() && is_xml_ws(static_cast<unsigned char>(text.back()))) {
        text.remove_suffix(1u);
    }
    return text;
}

inline bool is_name_start(unsigned char c) noexcept {
    return (c >= 'A' && c <= 'Z') || (c >= 'a' && c <= 'z') || c == '_' || c == ':' || c >= 0x80u;
}

inline bool is_name_char(unsigned char c) noexcept {
    return is_name_start(c) || (c >= '0' && c <= '9') || c == '-' || c == '.';
}

inline bool is_hex_digit(unsigned char c) noexcept {
    return (c >= '0' && c <= '9') || (c >= 'a' && c <= 'f') || (c >= 'A' && c <= 'F');
}

inline int hex_value(unsigned char c) noexcept {
    if (c >= '0' && c <= '9') {
        return static_cast<int>(c - '0');
    }
    if (c >= 'a' && c <= 'f') {
        return static_cast<int>(c - 'a') + 10;
    }
    if (c >= 'A' && c <= 'F') {
        return static_cast<int>(c - 'A') + 10;
    }
    return -1;
}

inline void append_utf8(std::string& out, std::uint32_t cp) {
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

inline void append_escaped_text(std::string& out, std::string_view text) {
    for (const char ch : text) {
        const unsigned char c = static_cast<unsigned char>(ch);
        if (c == '&') {
            out += "&amp;";
        } else if (c == '<') {
            out += "&lt;";
        } else if (c == '>') {
            out += "&gt;";
        } else {
            out.push_back(ch);
        }
    }
}

inline void append_escaped_attr(std::string& out, std::string_view text, char quote) {
    for (const char ch : text) {
        const unsigned char c = static_cast<unsigned char>(ch);
        if (c == '&') {
            out += "&amp;";
        } else if (c == '<') {
            out += "&lt;";
        } else if (c == '>') {
            out += "&gt;";
        } else if (c == '"' && quote == '"') {
            out += "&quot;";
        } else if (c == '\'' && quote == '\'') {
            out += "&apos;";
        } else {
            out.push_back(ch);
        }
    }
}

inline bool parse_finite_double(std::string_view text, double& out) {
    const std::string_view trimmed = trim_ws(text);
    if (trimmed.empty() || trimmed.size() > 128u) {
        return false;
    }
    const char* const first = trimmed.data();
    const char* const last = trimmed.data() + trimmed.size();
    double value = 0.0;
    const std::from_chars_result result = std::from_chars(first, last, value);
    if (result.ec != std::errc{} || result.ptr != last || !std::isfinite(value)) {
        return false;
    }
    out = value;
    return true;
}

inline std::string format_finite_double(double value) {
    char buffer[64];
    const std::to_chars_result result =
        std::to_chars(buffer, buffer + sizeof(buffer), value, std::chars_format::general, 15);
    if (result.ec != std::errc{}) {
        return {};
    }
    return std::string(buffer, result.ptr);
}

inline bool parse_u64_digits(std::string_view text, int base, std::uint64_t& out) {
    if (text.empty() || (base != 10 && base != 16)) {
        return false;
    }
    std::uint64_t value = 0u;
    for (const char ch : text) {
        const int digit = hex_value(static_cast<unsigned char>(ch));
        if (digit < 0 || digit >= base) {
            return false;
        }
        const auto udigit = static_cast<std::uint64_t>(digit);
        if (value > (std::numeric_limits<std::uint64_t>::max() - udigit) / static_cast<std::uint64_t>(base)) {
            return false;
        }
        value = value * static_cast<std::uint64_t>(base) + udigit;
    }
    out = value;
    return true;
}

inline std::string format_hex_width(std::uint64_t value, std::size_t width) {
    static constexpr char kDigits[] = "0123456789ABCDEF";
    if (width < 1u) {
        width = 1u;
    }
    if (width > 16u) {
        width = 16u;
    }
    std::string out(width, '0');
    for (std::size_t i = 0u; i < width; ++i) {
        const std::size_t shift = (width - 1u - i) * 4u;
        const auto nibble = static_cast<unsigned>((value >> shift) & 0xFull);
        out[i] = kDigits[nibble];
    }
    return out;
}

struct BitFormat {
    enum class Kind : std::uint8_t { Decimal, Hex8, Prefixed };
    Kind kind = Kind::Decimal;
    std::size_t width = 1u;
};

inline bool element_has_hex_flag(const XmlNode& node) {
    for (const XmlAttr& attr : node.attrs) {
        if (attr.name == "hex" && attr.value == "1") {
            return true;
        }
    }
    return false;
}

inline bool decode_bitset(const XmlNode& node, std::string_view raw, BitFormat& format, std::uint64_t& value) {
    const std::string_view text = trim_ws(raw);
    if (text.empty() || text.size() > 32u) {
        return false;
    }
    const bool hex_flag = element_has_hex_flag(node);
    const bool prefixed = text.size() >= 2u && text[0] == '0' && (text[1] == 'x' || text[1] == 'X');
    bool fixed8 = text.size() == 8u;
    if (fixed8) {
        for (const char ch : text) {
            if (!is_hex_digit(static_cast<unsigned char>(ch))) {
                fixed8 = false;
                break;
            }
        }
    }
    if (hex_flag) {
        format.kind = BitFormat::Kind::Hex8;
        format.width = 8u;
        std::string_view digits = text;
        if (prefixed) {
            digits.remove_prefix(2u);
        }
        return parse_u64_digits(digits, 16, value);
    }
    if (prefixed) {
        format.kind = BitFormat::Kind::Prefixed;
        const std::string_view digits = text.substr(2u);
        format.width = digits.size();
        return parse_u64_digits(digits, 16, value);
    }
    if (fixed8) {
        format.kind = BitFormat::Kind::Hex8;
        format.width = 8u;
        return parse_u64_digits(text, 16, value);
    }
    format.kind = BitFormat::Kind::Decimal;
    format.width = text.size();
    return parse_u64_digits(text, 10, value);
}

inline std::string encode_bitset(BitFormat format, std::uint64_t value) {
    if (format.kind == BitFormat::Kind::Decimal) {
        return std::to_string(value);
    }
    std::size_t width = format.width;
    std::size_t needed = 1u;
    std::uint64_t probe = value;
    while (probe > 0xFull) {
        probe >>= 4u;
        ++needed;
    }
    if (needed > width) {
        width = needed;
    }
    if (format.kind == BitFormat::Kind::Hex8 && width < 8u) {
        width = 8u;
    }
    const std::string digits = format_hex_width(value, width);
    if (format.kind == BitFormat::Kind::Prefixed) {
        return std::string("0x") + digits;
    }
    return digits;
}

inline bool parse_mask(std::string_view text, std::uint64_t& mask) {
    const std::string_view trimmed = trim_ws(text);
    if (trimmed.empty()) {
        return false;
    }
    if (trimmed.size() >= 2u && trimmed[0] == '0' && (trimmed[1] == 'x' || trimmed[1] == 'X')) {
        return parse_u64_digits(trimmed.substr(2u), 16, mask);
    }
    return parse_u64_digits(trimmed, 10, mask);
}

struct JsonParser {
    std::string_view input;
    std::size_t index = 0u;
    std::string error;

    [[nodiscard]] bool fail(const char* message) {
        error = "JSON: ";
        error += message;
        return false;
    }

    void skip_ws() {
        while (index < input.size()) {
            const unsigned char c = static_cast<unsigned char>(input[index]);
            if (c != ' ' && c != '\t' && c != '\n' && c != '\r') {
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
            if (out.array.size() >= kMaxOpsPerPatch) {
                return fail("array exceeds op limit");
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
        out.text.reserve(32u);
        while (index < input.size()) {
            const unsigned char c = static_cast<unsigned char>(input[index]);
            if (c == '"') {
                ++index;
                return true;
            }
            if (c == '\\') {
                ++index;
                if (index >= input.size()) {
                    return fail("unterminated escape");
                }
                const char esc = input[index];
                ++index;
                switch (esc) {
                case '"':
                case '\\':
                case '/':
                    out.text.push_back(esc);
                    break;
                case 'b':
                    out.text.push_back('\b');
                    break;
                case 'f':
                    out.text.push_back('\f');
                    break;
                case 'n':
                    out.text.push_back('\n');
                    break;
                case 'r':
                    out.text.push_back('\r');
                    break;
                case 't':
                    out.text.push_back('\t');
                    break;
                case 'u': {
                    std::uint32_t cp = 0u;
                    if (!read_hex4(cp)) {
                        return false;
                    }
                    if (cp >= 0xD800u && cp <= 0xDBFFu) {
                        if (index + 1u >= input.size() || input[index] != '\\' || input[index + 1u] != 'u') {
                            return fail("unpaired surrogate");
                        }
                        index += 2u;
                        std::uint32_t low = 0u;
                        if (!read_hex4(low) || low < 0xDC00u || low > 0xDFFFu) {
                            return fail("unpaired surrogate");
                        }
                        cp = 0x10000u + (((cp - 0xD800u) << 10u) | (low - 0xDC00u));
                    } else if (cp >= 0xDC00u && cp <= 0xDFFFu) {
                        return fail("unpaired surrogate");
                    }
                    if (cp == 0u) {
                        return fail("NUL in string");
                    }
                    append_utf8(out.text, cp);
                    break;
                }
                default:
                    return fail("invalid escape");
                }
                continue;
            }
            if (c < 0x20u) {
                return fail("raw control character in string");
            }
            out.text.push_back(static_cast<char>(c));
            ++index;
        }
        return fail("unterminated string");
    }

    [[nodiscard]] bool read_hex4(std::uint32_t& cp) {
        if (index + 4u > input.size()) {
            return fail("short unicode escape");
        }
        std::uint32_t value = 0u;
        for (int n = 0; n < 4; ++n) {
            const int digit = hex_value(static_cast<unsigned char>(input[index]));
            if (digit < 0) {
                return fail("invalid unicode escape");
            }
            value = (value << 4u) | static_cast<std::uint32_t>(digit);
            ++index;
        }
        cp = value;
        return true;
    }

    [[nodiscard]] bool consume_literal(std::string_view literal) {
        if (input.substr(index).size() < literal.size() || input.substr(index, literal.size()) != literal) {
            return false;
        }
        index += literal.size();
        return true;
    }

    [[nodiscard]] bool parse_bool(JsonValue& out) {
        out = JsonValue{};
        out.type = JsonValue::Type::Bool;
        if (consume_literal("true")) {
            out.bool_value = true;
            return true;
        }
        if (consume_literal("false")) {
            out.bool_value = false;
            return true;
        }
        return fail("invalid literal");
    }

    [[nodiscard]] bool parse_null(JsonValue& out) {
        if (!consume_literal("null")) {
            return fail("invalid literal");
        }
        out = JsonValue{};
        out.type = JsonValue::Type::Null;
        return true;
    }

    [[nodiscard]] bool parse_number(JsonValue& out) {
        const std::size_t start = index;
        if (index < input.size() && input[index] == '-') {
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
        bool is_int = true;
        if (index < input.size() && input[index] == '.') {
            is_int = false;
            ++index;
            if (index >= input.size() || input[index] < '0' || input[index] > '9') {
                return fail("invalid number");
            }
            while (index < input.size() && input[index] >= '0' && input[index] <= '9') {
                ++index;
            }
        }
        if (index < input.size() && (input[index] == 'e' || input[index] == 'E')) {
            is_int = false;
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
        const std::string_view slice = input.substr(start, index - start);
        double value = 0.0;
        const std::from_chars_result result = std::from_chars(slice.data(), slice.data() + slice.size(), value);
        if (result.ec != std::errc{} || result.ptr != slice.data() + slice.size() || !std::isfinite(value)) {
            return fail("invalid number");
        }
        out = JsonValue{};
        out.type = JsonValue::Type::Number;
        out.number = value;
        out.number_is_int = is_int;
        if (is_int) {
            long long signed_value = 0;
            const std::from_chars_result iresult =
                std::from_chars(slice.data(), slice.data() + slice.size(), signed_value);
            if (iresult.ec != std::errc{} || iresult.ptr != slice.data() + slice.size()) {
                return fail("integer out of range");
            }
            out.int_value = signed_value;
        }
        return true;
    }
};

inline const JsonValue* object_field(const JsonValue& object, std::string_view key) {
    if (object.type != JsonValue::Type::Object) {
        return nullptr;
    }
    const JsonValue* found = nullptr;
    for (const auto& entry : object.object) {
        if (entry.first == key) {
            found = &entry.second;
        }
    }
    return found;
}

inline bool require_string(const JsonValue& object, const char* key, std::string& dest, bool required, std::string& error) {
    const JsonValue* field = object_field(object, key);
    if (field == nullptr) {
        if (required) {
            error = std::string("JSON: missing string '") + key + "'";
            return false;
        }
        return true;
    }
    if (field->type != JsonValue::Type::String) {
        error = std::string("JSON: field '") + key + "' must be a string";
        return false;
    }
    dest = field->text;
    return true;
}

struct XmlParser {
    std::string_view input;
    std::size_t index = 0u;
    std::size_t nodes = 0u;
    std::uint64_t next_id = 1u;
    std::string error;

    [[nodiscard]] bool fail_at(const char* message) {
        error = "XML: ";
        error += message;
        error += " at line ";
        error += std::to_string(line_number());
        return false;
    }

    [[nodiscard]] std::size_t line_number() const {
        std::size_t line = 1u;
        const std::size_t end = std::min(index, input.size());
        for (std::size_t i = 0u; i < end; ++i) {
            if (input[i] == '\n') {
                ++line;
            }
        }
        return line;
    }

    [[nodiscard]] bool bump_node() {
        ++nodes;
        if (nodes > kMaxXmlNodes) {
            error = "XML: node limit exceeded";
            return false;
        }
        return true;
    }

    [[nodiscard]] bool starts_with(std::string_view prefix) const {
        return input.size() - index >= prefix.size() && input.substr(index, prefix.size()) == prefix;
    }

    [[nodiscard]] bool parse_document(XmlNode& document) {
        document = XmlNode{};
        document.kind = NodeKind::Element;
        document.name.clear();
        if (!input.empty() && static_cast<unsigned char>(input.front()) == 0xEFu) {
            return fail_at("rejected byte order mark or non-UTF8 markup");
        }
        for (const char ch : input) {
            if (ch == '\0') {
                return fail_at("NUL byte");
            }
        }
        std::vector<XmlNode> stack;
        while (index < input.size()) {
            if (input[index] != '<') {
                XmlNode text;
                text.kind = NodeKind::Text;
                if (!read_decoded_text(text.text, '<')) {
                    return false;
                }
                if (!text.text.empty()) {
                    if (!bump_node()) {
                        return false;
                    }
                    if (!push_child(stack, document, std::move(text))) {
                        return false;
                    }
                }
                continue;
            }
            if (starts_with("<!--")) {
                XmlNode comment;
                comment.kind = NodeKind::Comment;
                index += 4u;
                const std::size_t end = input.find("-->", index);
                if (end == std::string_view::npos) {
                    return fail_at("unclosed comment");
                }
                comment.text = std::string(input.substr(index, end - index));
                index = end + 3u;
                if (!bump_node() || !push_child(stack, document, std::move(comment))) {
                    return false;
                }
                continue;
            }
            if (starts_with("<![CDATA[")) {
                XmlNode cdata;
                cdata.kind = NodeKind::CData;
                index += 9u;
                const std::size_t end = input.find("]]>", index);
                if (end == std::string_view::npos) {
                    return fail_at("unclosed CDATA");
                }
                cdata.text = std::string(input.substr(index, end - index));
                index = end + 3u;
                if (!bump_node() || !push_child(stack, document, std::move(cdata))) {
                    return false;
                }
                continue;
            }
            if (starts_with("<?")) {
                XmlNode pi;
                pi.kind = NodeKind::Pi;
                index += 2u;
                const std::size_t end = input.find("?>", index);
                if (end == std::string_view::npos) {
                    return fail_at("unclosed processing instruction");
                }
                pi.text = std::string(input.substr(index, end - index));
                index = end + 2u;
                if (!bump_node() || !push_child(stack, document, std::move(pi))) {
                    return false;
                }
                continue;
            }
            if (starts_with("</")) {
                index += 2u;
                std::string name;
                if (!read_name(name)) {
                    return fail_at("invalid end tag");
                }
                skip_ws();
                if (index >= input.size() || input[index] != '>') {
                    return fail_at("unclosed end tag");
                }
                ++index;
                if (stack.empty()) {
                    return fail_at("end tag without an open element");
                }
                if (stack.back().name != name) {
                    error = "XML: expected </" + stack.back().name + "> but found </" + name + ">";
                    return false;
                }
                XmlNode finished = std::move(stack.back());
                stack.pop_back();
                if (!push_child(stack, document, std::move(finished))) {
                    return false;
                }
                continue;
            }
            if (starts_with("<!")) {
                XmlNode misc;
                misc.kind = NodeKind::Misc;
                const std::size_t end = input.find('>', index);
                if (end == std::string_view::npos) {
                    return fail_at("unclosed declaration");
                }
                misc.text = std::string(input.substr(index, end - index + 1u));
                index = end + 1u;
                if (!bump_node() || !push_child(stack, document, std::move(misc))) {
                    return false;
                }
                continue;
            }
            XmlNode element;
            element.kind = NodeKind::Element;
            if (!parse_start_tag(element)) {
                return false;
            }
            if (!bump_node()) {
                return false;
            }
            element.id = next_id++;
            if (element.self_closing) {
                if (!push_child(stack, document, std::move(element))) {
                    return false;
                }
                continue;
            }
            if (stack.size() >= kMaxXmlDepth) {
                return fail_at("nesting exceeds 128");
            }
            stack.push_back(std::move(element));
        }
        if (!stack.empty()) {
            error = "XML: unclosed element " + stack.back().name;
            return false;
        }
        return true;
    }

    [[nodiscard]] bool push_child(std::vector<XmlNode>& stack, XmlNode& document, XmlNode child) {
        std::vector<XmlNode>& kids = stack.empty() ? document.children : stack.back().children;
        if (kids.size() >= kMaxXmlNodes) {
            error = "XML: node limit exceeded";
            return false;
        }
        kids.push_back(std::move(child));
        return true;
    }

    void skip_ws() {
        while (index < input.size() && is_xml_ws(static_cast<unsigned char>(input[index]))) {
            ++index;
        }
    }

    [[nodiscard]] bool read_name(std::string& name) {
        if (index >= input.size() || !is_name_start(static_cast<unsigned char>(input[index]))) {
            return false;
        }
        const std::size_t start = index;
        ++index;
        while (index < input.size() && is_name_char(static_cast<unsigned char>(input[index]))) {
            ++index;
        }
        if (index - start > 1024u) {
            return false;
        }
        name.assign(input.substr(start, index - start));
        return true;
    }

    [[nodiscard]] bool parse_start_tag(XmlNode& element) {
        if (index >= input.size() || input[index] != '<') {
            return fail_at("expected start tag");
        }
        ++index;
        if (!read_name(element.name)) {
            return fail_at("invalid tag name");
        }
        while (index < input.size()) {
            const bool spaced = is_xml_ws(static_cast<unsigned char>(input[index]));
            skip_ws();
            if (index >= input.size()) {
                return fail_at("unclosed start tag");
            }
            if (input[index] == '>') {
                element.space_before_end = false;
                ++index;
                element.self_closing = false;
                return true;
            }
            if (input[index] == '/') {
                element.space_before_end = spaced;
                ++index;
                if (index >= input.size() || input[index] != '>') {
                    return fail_at("malformed empty-element tag");
                }
                ++index;
                element.self_closing = true;
                return true;
            }
            if (element.attrs.size() >= kMaxAttrsPerElement) {
                return fail_at("too many attributes");
            }
            XmlAttr attr;
            if (!read_name(attr.name)) {
                return fail_at("invalid attribute name");
            }
            for (const XmlAttr& existing : element.attrs) {
                if (existing.name == attr.name) {
                    return fail_at("duplicate attribute");
                }
            }
            skip_ws();
            if (index >= input.size() || input[index] != '=') {
                return fail_at("expected '=' after attribute");
            }
            ++index;
            skip_ws();
            if (index >= input.size() || (input[index] != '"' && input[index] != '\'')) {
                return fail_at("expected quoted attribute value");
            }
            attr.quote = input[index];
            ++index;
            if (!read_decoded_text(attr.value, attr.quote)) {
                return false;
            }
            if (index >= input.size() || input[index] != attr.quote) {
                return fail_at("unterminated attribute");
            }
            ++index;
            element.attrs.push_back(std::move(attr));
        }
        return fail_at("unclosed start tag");
    }

    [[nodiscard]] bool read_decoded_text(std::string& dest, char terminator) {
        dest.clear();
        while (index < input.size()) {
            const char ch = input[index];
            if (ch == terminator) {
                return true;
            }
            if (ch == '<') {
                return fail_at("bare '<' in text");
            }
            if (ch == '&') {
                ++index;
                std::string decoded;
                if (!read_entity(decoded)) {
                    return false;
                }
                dest += decoded;
                continue;
            }
            dest.push_back(ch);
            ++index;
        }
        if (terminator == '<') {
            return true;
        }
        return fail_at("unterminated text");
    }

    [[nodiscard]] bool read_entity(std::string& decoded) {
        const std::size_t semi = input.find(';', index);
        if (semi == std::string_view::npos || semi - index > 16u) {
            return fail_at("malformed entity");
        }
        const std::string_view body = input.substr(index, semi - index);
        index = semi + 1u;
        if (body == "amp") {
            decoded = "&";
            return true;
        }
        if (body == "lt") {
            decoded = "<";
            return true;
        }
        if (body == "gt") {
            decoded = ">";
            return true;
        }
        if (body == "quot") {
            decoded = "\"";
            return true;
        }
        if (body == "apos") {
            decoded = "'";
            return true;
        }
        if (body.empty() || (body[0] != '#')) {
            return fail_at("unknown entity");
        }
        std::uint64_t code = 0u;
        if (body.size() >= 2u && (body[1] == 'x' || body[1] == 'X')) {
            if (!parse_u64_digits(body.substr(2u), 16, code)) {
                return fail_at("bad numeric entity");
            }
        } else if (!parse_u64_digits(body.substr(1u), 10, code)) {
            return fail_at("bad numeric entity");
        }
        if (code == 0u || code > 0x10FFFFu || (code >= 0xD800u && code <= 0xDFFFu)) {
            return fail_at("illegal numeric entity");
        }
        append_utf8(decoded, static_cast<std::uint32_t>(code));
        return true;
    }
};

inline void write_node(const XmlNode& node, std::string& out) {
    switch (node.kind) {
    case NodeKind::Text:
        append_escaped_text(out, node.text);
        return;
    case NodeKind::Comment:
        out += "<!--";
        out += node.text;
        out += "-->";
        return;
    case NodeKind::CData:
        out += "<![CDATA[";
        out += node.text;
        out += "]]>";
        return;
    case NodeKind::Pi:
        out += "<?";
        out += node.text;
        out += "?>";
        return;
    case NodeKind::Misc:
        out += node.text;
        return;
    case NodeKind::Element:
        break;
    }
    out.push_back('<');
    out += node.name;
    for (const XmlAttr& attr : node.attrs) {
        out.push_back(' ');
        out += attr.name;
        out.push_back('=');
        out.push_back(attr.quote);
        append_escaped_attr(out, attr.value, attr.quote);
        out.push_back(attr.quote);
    }
    if (node.self_closing && node.children.empty()) {
        if (node.space_before_end) {
            out.push_back(' ');
        }
        out += "/>";
        return;
    }
    out.push_back('>');
    for (const XmlNode& child : node.children) {
        write_node(child, out);
    }
    out += "</";
    out += node.name;
    out.push_back('>');
}

inline void write_document(const XmlNode& document, std::string& out) {
    out.clear();
    out.reserve(256u);
    for (const XmlNode& child : document.children) {
        write_node(child, out);
    }
}

inline std::string direct_text(const XmlNode& node) {
    std::string combined;
    for (const XmlNode& child : node.children) {
        if (child.kind == NodeKind::Text) {
            combined += child.text;
        }
    }
    return std::string(trim_ws(combined));
}

inline bool whitespace_only(const XmlNode& node) {
    if (node.kind != NodeKind::Text) {
        return false;
    }
    return trim_ws(node.text).empty();
}

inline bool split_path(std::string_view path, std::vector<Seg>& out, std::string& error) {
    out.clear();
    if (path.empty() || path.size() > 4096u) {
        error = "empty or oversized selector";
        return false;
    }
    std::size_t index = 0u;
    while (index < path.size()) {
        if (path[index] == '/') {
            error = "empty selector segment";
            return false;
        }
        Seg seg;
        const std::size_t start = index;
        while (index < path.size() && path[index] != '/' && path[index] != '[') {
            ++index;
        }
        seg.tag.assign(path.substr(start, index - start));
        if (seg.tag.empty() || seg.tag.size() > 1024u) {
            error = "invalid selector tag";
            return false;
        }
        if (index < path.size() && path[index] == '[') {
            const std::size_t end = path.find(']', index + 1u);
            if (end == std::string_view::npos) {
                error = "unclosed selector predicate";
                return false;
            }
            const std::string_view body = path.substr(index + 1u, end - (index + 1u));
            index = end + 1u;
            if (body.empty()) {
                error = "empty selector predicate";
                return false;
            }
            bool digits = true;
            for (const char ch : body) {
                if (ch < '0' || ch > '9') {
                    digits = false;
                    break;
                }
            }
            if (digits) {
                if (body.size() > 1u && body[0] == '0') {
                    error = "invalid selector index";
                    return false;
                }
                std::uint64_t ordinal = 0u;
                if (!parse_u64_digits(body, 10, ordinal)) {
                    error = "invalid selector index";
                    return false;
                }
                seg.pred = Seg::Pred::Index;
                seg.index = static_cast<std::size_t>(ordinal);
            } else if (body.size() >= 7u && body.substr(0u, 7u) == "text()=") {
                seg.pred = Seg::Pred::Text;
                seg.value.assign(body.substr(7u));
            } else if (body.front() == '@') {
                const std::size_t eq = body.find('=');
                if (eq == std::string_view::npos || eq <= 1u) {
                    error = "invalid attribute predicate";
                    return false;
                }
                seg.pred = Seg::Pred::Attr;
                seg.key.assign(body.substr(1u, eq - 1u));
                seg.value.assign(body.substr(eq + 1u));
            } else {
                const std::size_t eq = body.find('=');
                if (eq == std::string_view::npos || eq == 0u) {
                    error = "invalid child predicate";
                    return false;
                }
                seg.pred = Seg::Pred::Child;
                seg.key.assign(body.substr(0u, eq));
                seg.value.assign(body.substr(eq + 1u));
            }
        }
        out.push_back(std::move(seg));
        if (index == path.size()) {
            break;
        }
        if (path[index] != '/') {
            error = "trailing junk in selector";
            return false;
        }
        ++index;
        if (index >= path.size()) {
            error = "trailing slash in selector";
            return false;
        }
    }
    if (out.empty() || out.size() > kMaxXmlDepth) {
        error = "selector depth rejected";
        return false;
    }
    return true;
}

inline bool predicate_matches(const XmlNode& node, const Seg& seg) {
    if (seg.pred == Seg::Pred::None || seg.pred == Seg::Pred::Index) {
        return true;
    }
    if (seg.pred == Seg::Pred::Text) {
        return direct_text(node) == seg.value;
    }
    if (seg.pred == Seg::Pred::Attr) {
        for (const XmlAttr& attr : node.attrs) {
            if (attr.name == seg.key && attr.value == seg.value) {
                return true;
            }
        }
        return false;
    }
    for (const XmlNode& child : node.children) {
        if (child.kind == NodeKind::Element && child.name == seg.key && direct_text(child) == seg.value) {
            return true;
        }
    }
    return false;
}

struct Hit {
    XmlNode* parent = nullptr;
    std::size_t index = 0u;
    XmlNode* node = nullptr;
};

inline bool find_child(XmlNode& parent, const Seg& seg, std::size_t& out_index) {
    std::size_t seen = 0u;
    for (std::size_t i = 0u; i < parent.children.size(); ++i) {
        XmlNode& child = parent.children[i];
        if (child.kind != NodeKind::Element || child.name != seg.tag) {
            continue;
        }
        bool matched = false;
        if (seg.pred == Seg::Pred::Index) {
            matched = seen == seg.index;
            ++seen;
        } else {
            matched = predicate_matches(child, seg);
        }
        if (matched) {
            out_index = i;
            return true;
        }
    }
    return false;
}

inline bool locate(XmlNode& document, const std::vector<Seg>& segs, Hit& hit) {
    XmlNode* parent = &document;
    std::size_t index = 0u;
    for (std::size_t depth = 0u; depth < segs.size(); ++depth) {
        if (!find_child(*parent, segs[depth], index)) {
            return false;
        }
        if (depth + 1u == segs.size()) {
            hit.parent = parent;
            hit.index = index;
            hit.node = &parent->children[index];
            return true;
        }
        parent = &parent->children[index];
    }
    return false;
}

inline XmlAttr* find_attr(XmlNode& node, std::string_view name) {
    for (XmlAttr& attr : node.attrs) {
        if (attr.name == name) {
            return &attr;
        }
    }
    return nullptr;
}

inline void replace_text_content(XmlNode& node, std::string value) {
    node.children.clear();
    node.self_closing = false;
    if (!value.empty()) {
        XmlNode text;
        text.kind = NodeKind::Text;
        text.text = std::move(value);
        node.children.push_back(std::move(text));
    }
}

inline bool extract_element(std::string_view fragment, XmlNode& element, std::string& error) {
    if (fragment.size() > kMaxDocumentBytes) {
        error = "XML: fragment exceeds size limit";
        return false;
    }
    XmlParser parser;
    parser.input = fragment;
    XmlNode document;
    if (!parser.parse_document(document)) {
        error = parser.error;
        return false;
    }
    const XmlNode* found = nullptr;
    for (const XmlNode& child : document.children) {
        if (child.kind == NodeKind::Text && trim_ws(child.text).empty()) {
            continue;
        }
        if (child.kind != NodeKind::Element || found != nullptr) {
            error = "XML: fragment must contain one element";
            return false;
        }
        found = &child;
    }
    if (found == nullptr) {
        error = "XML: fragment must contain one element";
        return false;
    }
    element = *found;
    return true;
}

inline bool child_text_equals(const XmlNode& parent, std::string_view child_name, std::string_view expected) {
    for (const XmlNode& child : parent.children) {
        if (child.kind == NodeKind::Element && child.name == child_name && direct_text(child) == expected) {
            return true;
        }
    }
    return false;
}

inline void append_formatted(XmlNode& parent, XmlNode child) {
    parent.self_closing = false;
    if (!parent.children.empty() && whitespace_only(parent.children.back())) {
        std::string indent = "\n";
        for (std::size_t i = parent.children.size(); i-- > 0u;) {
            if (parent.children[i].kind == NodeKind::Element) {
                if (i > 0u && parent.children[i - 1u].kind == NodeKind::Text) {
                    indent = parent.children[i - 1u].text;
                }
                break;
            }
        }
        XmlNode pad;
        pad.kind = NodeKind::Text;
        pad.text = std::move(indent);
        parent.children.insert(parent.children.end() - 1, std::move(pad));
        parent.children.insert(parent.children.end() - 1, std::move(child));
        return;
    }
    parent.children.push_back(std::move(child));
}

struct FieldWriter {
    std::string mod;
};

struct BitTouch {
    std::string mod;
    std::uint64_t sets = 0u;
    std::uint64_t clears = 0u;
};

struct ApplyState {
    ApplyReport* report = nullptr;
    std::string target;
    std::map<std::pair<std::uint64_t, std::string>, FieldWriter> writers;
    std::map<std::pair<std::uint64_t, std::string>, std::vector<BitTouch>> bits;
    std::map<std::string, std::string> removed_paths;
};

inline void note_conflict(ApplyState& state,
                          const std::string& path,
                          const std::string& field,
                          const std::string& earlier,
                          const std::string& later,
                          const char* detail) {
    ConflictEntry entry;
    entry.target = state.target;
    entry.path = path;
    entry.field = field;
    entry.mod_a = earlier;
    entry.mod_b = later;
    entry.detail = detail;
    state.report->conflicts.push_back(std::move(entry));
}

inline void note_destructive(ApplyState& state,
                             std::uint64_t node_id,
                             const std::string& path,
                             const std::string& field,
                             const std::string& mod,
                             const char* detail) {
    const auto key = std::make_pair(node_id, field);
    const auto it = state.writers.find(key);
    if (it != state.writers.end() && it->second.mod != mod) {
        note_conflict(state, path, field, it->second.mod, mod, detail);
    }
    state.writers[key] = FieldWriter{mod};
}

inline void note_bits(ApplyState& state,
                      std::uint64_t node_id,
                      const std::string& path,
                      const std::string& field,
                      const std::string& mod,
                      bool setting,
                      std::uint64_t mask) {
    auto& touches = state.bits[std::make_pair(node_id, field)];
    for (const BitTouch& touch : touches) {
        if (touch.mod == mod) {
            continue;
        }
        const std::uint64_t overlap = setting ? (mask & touch.clears) : (mask & touch.sets);
        if (overlap != 0u) {
            note_conflict(state, path, field, touch.mod, mod, "bitset overlap");
        }
    }
    for (BitTouch& touch : touches) {
        if (touch.mod == mod) {
            if (setting) {
                touch.sets |= mask;
            } else {
                touch.clears |= mask;
            }
            return;
        }
    }
    BitTouch created;
    created.mod = mod;
    if (setting) {
        created.sets = mask;
    } else {
        created.clears = mask;
    }
    touches.push_back(std::move(created));
}

inline void skip_missing(ApplyState& state, const PatchDocument& doc, const PatchOp& op) {
    ++state.report->skipped_ops;
    state.report->missing_targets.push_back(doc.mod + ": " + op.path);
}

inline void skip_error(ApplyState& state, const std::string& message) {
    ++state.report->skipped_ops;
    state.report->errors.push_back(message);
}

inline void skip_warning(ApplyState& state, const std::string& message) {
    ++state.report->skipped_ops;
    state.report->warnings.push_back(message);
}

inline std::string read_scalar_text(const XmlNode& node) {
    return direct_text(node);
}

inline bool mutate_number(std::string& storage, const PatchOp& op, bool scale, std::string& problem) {
    double current = 0.0;
    if (!parse_finite_double(storage, current)) {
        problem = "non-numeric";
        return false;
    }
    double next = scale ? (current * op.factor) : (current + op.delta);
    if (!std::isfinite(next)) {
        problem = "non-finite";
        return false;
    }
    if (op.has_min && next < op.min_value) {
        next = op.min_value;
    }
    if (op.has_max && next > op.max_value) {
        next = op.max_value;
    }
    if (!std::isfinite(next)) {
        problem = "non-finite";
        return false;
    }
    storage = format_finite_double(next);
    if (storage.empty()) {
        problem = "format";
        return false;
    }
    return true;
}

inline void apply_one(ApplyState& state, XmlNode& document, const PatchDocument& doc, const PatchOp& op) {
    std::vector<Seg> segs;
    std::string error;
    if (!split_path(op.path, segs, error)) {
        skip_error(state, doc.mod + ": " + error + " at " + op.path);
        return;
    }
    Hit hit;
    if (!locate(document, segs, hit) || hit.node == nullptr) {
        const auto removed = state.removed_paths.find(op.path);
        if (op.op == "remove_node" && removed != state.removed_paths.end() && removed->second != doc.mod) {
            note_conflict(state, op.path, "#node", removed->second, doc.mod, "remove_node");
        }
        skip_missing(state, doc, op);
        return;
    }
    XmlNode& node = *hit.node;

    if (op.op == "set_attr") {
        if (!op.has_attr || op.attr.empty() || !op.has_value) {
            skip_error(state, doc.mod + ": set_attr missing attr or value at " + op.path);
            return;
        }
        note_destructive(state, node.id, op.path, std::string("@") + op.attr, doc.mod, "set_attr");
        if (XmlAttr* attr = find_attr(node, op.attr)) {
            attr->value = op.value;
        } else {
            XmlAttr created;
            created.name = op.attr;
            created.value = op.value;
            node.attrs.push_back(std::move(created));
        }
        ++state.report->applied_ops;
        return;
    }

    if (op.op == "scale_attr" || op.op == "add_attr") {
        const bool scale = op.op == "scale_attr";
        if (op.attr.empty() || (scale && !op.has_factor) || (!scale && !op.has_delta)) {
            skip_error(state, doc.mod + ": numeric op missing attr or operand at " + op.path);
            return;
        }
        if ((scale && !std::isfinite(op.factor)) || (!scale && !std::isfinite(op.delta)) ||
            (op.has_min && !std::isfinite(op.min_value)) || (op.has_max && !std::isfinite(op.max_value))) {
            skip_warning(state, doc.mod + ": non-finite operand at " + op.path);
            return;
        }
        XmlAttr* attr = find_attr(node, op.attr);
        if (attr == nullptr) {
            skip_missing(state, doc, op);
            return;
        }
        std::string problem;
        if (!mutate_number(attr->value, op, scale, problem)) {
            skip_warning(state, doc.mod + ": " + problem + " value at " + op.path);
            return;
        }
        ++state.report->applied_ops;
        return;
    }

    if (op.op == "set_text") {
        if (!op.has_value) {
            skip_error(state, doc.mod + ": set_text missing value at " + op.path);
            return;
        }
        note_destructive(state, node.id, op.path, "#text", doc.mod, "set_text");
        replace_text_content(node, op.value);
        ++state.report->applied_ops;
        return;
    }

    if (op.op == "bitset_set" || op.op == "bitset_clear") {
        if (!op.has_mask) {
            skip_error(state, doc.mod + ": bitset missing mask at " + op.path);
            return;
        }
        std::uint64_t mask = 0u;
        if (!parse_mask(op.mask, mask)) {
            skip_error(state, doc.mod + ": bad bitset mask at " + op.path);
            return;
        }
        const bool on_attr = op.has_attr && !op.attr.empty();
        const std::string field = on_attr ? (std::string("@") + op.attr) : std::string("#text");
        std::string current;
        XmlAttr* attr = nullptr;
        if (on_attr) {
            attr = find_attr(node, op.attr);
            if (attr == nullptr) {
                skip_missing(state, doc, op);
                return;
            }
            current = attr->value;
        } else {
            current = read_scalar_text(node);
        }
        BitFormat format;
        std::uint64_t value = 0u;
        if (!decode_bitset(node, current, format, value)) {
            skip_warning(state, doc.mod + ": non-numeric bitset at " + op.path);
            return;
        }
        note_bits(state, node.id, op.path, field, doc.mod, op.op == "bitset_set", mask);
        if (op.op == "bitset_set") {
            value |= mask;
        } else {
            value &= ~mask;
        }
        const std::string encoded = encode_bitset(format, value);
        if (on_attr) {
            attr->value = encoded;
        } else {
            replace_text_content(node, encoded);
        }
        ++state.report->applied_ops;
        return;
    }

    if (op.op == "append_child") {
        if (!op.has_xml) {
            skip_error(state, doc.mod + ": append_child missing xml at " + op.path);
            return;
        }
        XmlNode child;
        if (!extract_element(op.xml, child, error)) {
            skip_error(state, doc.mod + ": " + error);
            return;
        }
        bool duplicate = false;
        if (op.has_dedupe_text) {
            for (const XmlNode& existing : node.children) {
                if (existing.kind == NodeKind::Element && direct_text(existing) == op.dedupe_text) {
                    duplicate = true;
                    break;
                }
            }
        }
        if (!duplicate && !op.dedupe_child.empty()) {
            for (const XmlNode& existing : node.children) {
                if (existing.kind == NodeKind::Element &&
                    child_text_equals(existing, op.dedupe_child, op.dedupe_value)) {
                    duplicate = true;
                    break;
                }
            }
        }
        if (duplicate) {
            ++state.report->skipped_ops;
            return;
        }
        append_formatted(node, std::move(child));
        ++state.report->applied_ops;
        return;
    }

    if (op.op == "remove_node") {
        note_destructive(state, node.id, op.path, "#node", doc.mod, "remove_node");
        state.removed_paths[op.path] = doc.mod;
        if (hit.parent != nullptr) {
            hit.parent->children.erase(hit.parent->children.begin() +
                                       static_cast<std::ptrdiff_t>(hit.index));
        }
        ++state.report->applied_ops;
        return;
    }

    if (op.op == "upsert_item") {
        if (op.match_child.empty() || !op.has_xml) {
            skip_error(state, doc.mod + ": upsert_item missing match or xml at " + op.path);
            return;
        }
        XmlNode incoming;
        if (!extract_element(op.xml, incoming, error)) {
            skip_error(state, doc.mod + ": " + error);
            return;
        }
        const std::string& tag = incoming.name;
        for (XmlNode& child : node.children) {
            if (child.kind == NodeKind::Element && child.name == tag &&
                child_text_equals(child, op.match_child, op.match_value)) {
                const std::uint64_t kept_id = child.id;
                child = std::move(incoming);
                child.id = kept_id;
                ++state.report->applied_ops;
                return;
            }
        }
        append_formatted(node, std::move(incoming));
        ++state.report->applied_ops;
        return;
    }

    skip_error(state, doc.mod + ": unknown op '" + op.op + "'");
}

inline bool fill_op(const JsonValue& object, PatchOp& op, std::string& error) {
    if (!require_string(object, "op", op.op, true, error)) {
        return false;
    }
    if (!require_string(object, "path", op.path, true, error)) {
        return false;
    }
    const JsonValue* attr = object_field(object, "attr");
    if (attr != nullptr) {
        if (attr->type != JsonValue::Type::String) {
            error = "JSON: field 'attr' must be a string";
            return false;
        }
        op.has_attr = true;
        op.attr = attr->text;
    }
    const JsonValue* value = object_field(object, "value");
    if (value != nullptr) {
        if (value->type != JsonValue::Type::String) {
            error = "JSON: field 'value' must be a string";
            return false;
        }
        op.has_value = true;
        op.value = value->text;
    }
    if (!require_string(object, "xml", op.xml, false, error)) {
        return false;
    }
    op.has_xml = object_field(object, "xml") != nullptr;
    const JsonValue* mask = object_field(object, "mask");
    if (mask != nullptr) {
        if (mask->type != JsonValue::Type::String) {
            error = "JSON: field 'mask' must be a string";
            return false;
        }
        op.has_mask = true;
        op.mask = mask->text;
    }
    const JsonValue* dedupe = object_field(object, "dedupe_text");
    if (dedupe != nullptr) {
        if (dedupe->type != JsonValue::Type::String) {
            error = "JSON: field 'dedupe_text' must be a string";
            return false;
        }
        op.has_dedupe_text = true;
        op.dedupe_text = dedupe->text;
    }
    if (!require_string(object, "dedupe_child", op.dedupe_child, false, error) ||
        !require_string(object, "dedupe_value", op.dedupe_value, false, error) ||
        !require_string(object, "match_child", op.match_child, false, error) ||
        !require_string(object, "match_value", op.match_value, false, error)) {
        return false;
    }
    const auto take_number = [&](const char* key, double& dest, bool& present) -> bool {
        const JsonValue* field = object_field(object, key);
        if (field == nullptr) {
            return true;
        }
        if (field->type != JsonValue::Type::Number || !std::isfinite(field->number)) {
            error = std::string("JSON: field '") + key + "' must be a finite number";
            return false;
        }
        dest = field->number;
        present = true;
        return true;
    };
    return take_number("factor", op.factor, op.has_factor) && take_number("delta", op.delta, op.has_delta) &&
           take_number("min", op.min_value, op.has_min) && take_number("max", op.max_value, op.has_max);
}

}  // namespace detail

[[nodiscard]] inline bool parse_patch_document(std::string_view json,
                                                std::string_view source_path,
                                                PatchDocument& out,
                                                std::string& error) {
    out = PatchDocument{};
    error.clear();
    if (json.size() > kMaxDocumentBytes) {
        error = "JSON: document exceeds size limit";
        return false;
    }
    if (!source_path.empty() && source_path.size() > 4096u) {
        error = "JSON: source path too long";
        return false;
    }
    for (const char ch : source_path) {
        if (ch == '\0') {
            error = "JSON: NUL in source path";
            return false;
        }
    }
    detail::JsonParser parser;
    parser.input = json;
    if (!json.empty() && static_cast<unsigned char>(json.front()) == 0xEFu) {
        error = "JSON: invalid leading byte";
        return false;
    }
    detail::JsonValue root;
    if (!parser.parse_value(root, 0u)) {
        error = parser.error.empty() ? "JSON: parse failed" : parser.error;
        return false;
    }
    parser.skip_ws();
    if (parser.index != json.size()) {
        error = "JSON: trailing data";
        return false;
    }
    if (root.type != detail::JsonValue::Type::Object) {
        error = "JSON: patch must be an object";
        return false;
    }
    PatchDocument doc;
    doc.source_path.assign(source_path);
    if (!detail::require_string(root, "schema", doc.schema, true, error)) {
        return false;
    }
    if (doc.schema != kSchemaId) {
        error = "schema must be vise.xml_patch.v1";
        return false;
    }
    if (!detail::require_string(root, "mod", doc.mod, true, error)) {
        return false;
    }
    if (doc.mod.empty() || doc.mod.size() > 256u) {
        error = "JSON: mod name missing or too long";
        return false;
    }
    std::string target_raw;
    if (!detail::require_string(root, "target", target_raw, true, error)) {
        return false;
    }
    if (!normalize_vfs_path(target_raw, doc.target)) {
        error = "target rejected by virtual path rules";
        return false;
    }
    const detail::JsonValue* priority = detail::object_field(root, "priority");
    if (priority != nullptr) {
        if (priority->type != detail::JsonValue::Type::Number || !priority->number_is_int) {
            error = "JSON: priority must be an integer";
            return false;
        }
        if (priority->int_value < static_cast<long long>(std::numeric_limits<int>::min()) ||
            priority->int_value > static_cast<long long>(std::numeric_limits<int>::max())) {
            error = "JSON: priority out of range";
            return false;
        }
        doc.priority = static_cast<int>(priority->int_value);
    }
    const detail::JsonValue* ops = detail::object_field(root, "ops");
    if (ops == nullptr || ops->type != detail::JsonValue::Type::Array) {
        error = "JSON: ops must be an array";
        return false;
    }
    if (ops->array.size() > kMaxOpsPerPatch) {
        error = "JSON: too many ops";
        return false;
    }
    doc.ops.reserve(ops->array.size());
    for (const detail::JsonValue& item : ops->array) {
        if (item.type != detail::JsonValue::Type::Object) {
            error = "JSON: op must be an object";
            return false;
        }
        PatchOp op;
        if (!detail::fill_op(item, op, error)) {
            return false;
        }
        doc.ops.push_back(std::move(op));
    }
    out = std::move(doc);
    return true;
}

[[nodiscard]] inline ApplyResult apply_patches(std::string_view xml, const std::vector<PatchDocument>& patches) {
    ApplyResult result;
    if (xml.size() > kMaxDocumentBytes) {
        result.report.errors.emplace_back("XML: document exceeds 16 MiB");
        return result;
    }
    detail::XmlParser parser;
    parser.input = xml;
    detail::XmlNode document;
    if (!parser.parse_document(document)) {
        result.report.errors.push_back(parser.error.empty() ? "XML: parse failed" : parser.error);
        return result;
    }
    std::vector<PatchDocument> ordered = patches;
    sort_patches(ordered);
    detail::ApplyState state;
    state.report = &result.report;
    if (!ordered.empty()) {
        state.target = ordered.front().target;
    }
    for (const PatchDocument& doc : ordered) {
        if (doc.schema != kSchemaId || doc.mod.empty() || doc.target.empty()) {
            result.report.errors.push_back("patch document failed validation");
            ++result.report.skipped_ops;
            continue;
        }
        if (doc.ops.size() > kMaxOpsPerPatch) {
            result.report.errors.push_back(doc.mod + ": too many ops");
            ++result.report.skipped_ops;
            continue;
        }
        for (const PatchOp& op : doc.ops) {
            detail::apply_one(state, document, doc, op);
        }
    }
    detail::write_document(document, result.xml);
    result.ok = result.report.errors.empty();
    return result;
}

}  // namespace vise_vfs::xml_patch
