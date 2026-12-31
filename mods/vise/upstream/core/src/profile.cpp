#include <vise/profile.hpp>

#include <algorithm>
#include <array>
#include <cstddef>
#include <cstdint>
#include <fstream>
#include <limits>
#include <memory>
#include <set>
#include <string>
#include <string_view>
#include <unordered_set>
#include <utility>
#include <vector>

#if !defined(_WIN32)
#include <cerrno>
#include <fcntl.h>
#include <sys/stat.h>
#include <unistd.h>
#endif

namespace vise::core {
namespace {

constexpr std::size_t max_profile_json_bytes = 1024u * 1024u;
constexpr std::size_t max_json_depth = 32u;
constexpr std::size_t max_json_values = 65536u;
constexpr std::size_t max_profile_directory_entries = 4096u;
constexpr std::string_view expected_schema = "vise.profile.v1";

struct JsonValue {
    using Array = std::vector<JsonValue>;
    using Object = std::vector<std::pair<std::string, JsonValue>>;

    enum class Kind {
        null_value,
        boolean,
        number,
        string,
        array,
        object,
    };

    Kind kind = Kind::null_value;
    bool bool_val = false;
    std::string str_val;
    std::unique_ptr<Array> array_storage;
    std::unique_ptr<Object> object_storage;

    JsonValue() noexcept;
    ~JsonValue() noexcept;
    JsonValue(JsonValue&&) noexcept;
    JsonValue& operator=(JsonValue&&) noexcept;
    JsonValue(const JsonValue&) = delete;
    JsonValue& operator=(const JsonValue&) = delete;

    Array& array();
    const Array& array() const noexcept;
    Object& object();
    const Object& object() const noexcept;
};

JsonValue::JsonValue() noexcept = default;
JsonValue::~JsonValue() noexcept = default;
JsonValue::JsonValue(JsonValue&&) noexcept = default;
JsonValue& JsonValue::operator=(JsonValue&&) noexcept = default;

JsonValue::Array& JsonValue::array()
{
    if (!array_storage)
        array_storage = std::make_unique<Array>();
    return *array_storage;
}

const JsonValue::Array& JsonValue::array() const noexcept
{
    static const Array empty;
    return array_storage ? *array_storage : empty;
}

JsonValue::Object& JsonValue::object()
{
    if (!object_storage)
        object_storage = std::make_unique<Object>();
    return *object_storage;
}

const JsonValue::Object& JsonValue::object() const noexcept
{
    static const Object empty;
    return object_storage ? *object_storage : empty;
}

bool is_json_whitespace(char ch) noexcept
{
    return ch == ' ' || ch == '\t' || ch == '\n' || ch == '\r';
}

bool is_ascii_digit(char ch) noexcept
{
    return ch >= '0' && ch <= '9';
}

int hex_digit_value(char ch) noexcept
{
    if (ch >= '0' && ch <= '9')
        return ch - '0';
    if (ch >= 'a' && ch <= 'f')
        return 10 + (ch - 'a');
    if (ch >= 'A' && ch <= 'F')
        return 10 + (ch - 'A');
    return -1;
}

bool is_lowercase_hex(char ch) noexcept
{
    return (ch >= '0' && ch <= '9') || (ch >= 'a' && ch <= 'f');
}

unsigned char ascii_lower(unsigned char ch) noexcept
{
    if (ch >= 'A' && ch <= 'Z')
        return static_cast<unsigned char>(ch - 'A' + 'a');
    return ch;
}

bool equals_ignore_ascii_case(std::string_view lhs, std::string_view rhs) noexcept
{
    if (lhs.size() != rhs.size())
        return false;
    for (std::size_t i = 0; i < lhs.size(); ++i) {
        if (ascii_lower(static_cast<unsigned char>(lhs[i])) !=
            ascii_lower(static_cast<unsigned char>(rhs[i]))) {
            return false;
        }
    }
    return true;
}

std::string format_hex_u32(uint32_t value)
{
    static constexpr char digits[] = "0123456789ABCDEF";
    std::string out = "0x00000000";
    for (std::size_t i = 0; i < 8; ++i) {
        const unsigned shift = static_cast<unsigned>((7u - i) * 4u);
        out[2u + i] = digits[(value >> shift) & 0x0Fu];
    }
    return out;
}

void append_utf8(std::string& out, uint32_t codepoint)
{
    if (codepoint <= 0x7Fu) {
        out.push_back(static_cast<char>(codepoint));
    } else if (codepoint <= 0x7FFu) {
        out.push_back(static_cast<char>(0xC0u | (codepoint >> 6u)));
        out.push_back(static_cast<char>(0x80u | (codepoint & 0x3Fu)));
    } else if (codepoint <= 0xFFFFu) {
        out.push_back(static_cast<char>(0xE0u | (codepoint >> 12u)));
        out.push_back(static_cast<char>(0x80u | ((codepoint >> 6u) & 0x3Fu)));
        out.push_back(static_cast<char>(0x80u | (codepoint & 0x3Fu)));
    } else {
        out.push_back(static_cast<char>(0xF0u | (codepoint >> 18u)));
        out.push_back(static_cast<char>(0x80u | ((codepoint >> 12u) & 0x3Fu)));
        out.push_back(static_cast<char>(0x80u | ((codepoint >> 6u) & 0x3Fu)));
        out.push_back(static_cast<char>(0x80u | (codepoint & 0x3Fu)));
    }
}

class JsonParser {
public:
    explicit JsonParser(std::string_view input) noexcept : input_(input) {}

    bool parse(JsonValue& root, std::string& error_message)
    {
        if (input_.size() > max_profile_json_bytes) {
            error_message = "profile JSON exceeds maximum supported size";
            return false;
        }

        pos_ = 0u;
        parsed_values_ = 0u;
        if (input_.size() >= 3u &&
            static_cast<unsigned char>(input_[0]) == 0xEFu &&
            static_cast<unsigned char>(input_[1]) == 0xBBu &&
            static_cast<unsigned char>(input_[2]) == 0xBFu) {
            pos_ = 3u;
        }

        skip_whitespace();
        if (pos_ >= input_.size()) {
            error_message = "empty JSON document";
            return false;
        }

        if (!parse_value(root, 0, error_message))
            return false;

        skip_whitespace();
        if (pos_ != input_.size()) {
            error_message = "unexpected trailing characters after JSON document";
            return false;
        }
        return true;
    }

private:
    void skip_whitespace() noexcept
    {
        while (pos_ < input_.size() && is_json_whitespace(input_[pos_]))
            ++pos_;
    }

    bool parse_hex4(uint16_t& out) noexcept
    {
        if (input_.size() - pos_ < 4u)
            return false;
        uint16_t value = 0;
        for (std::size_t i = 0; i < 4u; ++i) {
            const int digit = hex_digit_value(input_[pos_++]);
            if (digit < 0)
                return false;
            value = static_cast<uint16_t>((value << 4u) | static_cast<uint16_t>(digit));
        }
        out = value;
        return true;
    }

    bool parse_string(std::string& out, std::string& error_message)
    {
        if (pos_ >= input_.size() || input_[pos_] != '"') {
            error_message = "expected '\"' to start JSON string";
            return false;
        }
        ++pos_;
        out.clear();

        while (pos_ < input_.size()) {
            const unsigned char ch = static_cast<unsigned char>(input_[pos_++]);
            if (ch == '"')
                return true;
            if (ch < 0x20u) {
                error_message = "unescaped control character in JSON string";
                return false;
            }
            if (ch != '\\') {
                out.push_back(static_cast<char>(ch));
                continue;
            }

            if (pos_ >= input_.size()) {
                error_message = "unterminated escape sequence in JSON string";
                return false;
            }
            const char esc = input_[pos_++];
            switch (esc) {
            case '"':
                out.push_back('"');
                break;
            case '\\':
                out.push_back('\\');
                break;
            case '/':
                out.push_back('/');
                break;
            case 'b':
                out.push_back('\b');
                break;
            case 'f':
                out.push_back('\f');
                break;
            case 'n':
                out.push_back('\n');
                break;
            case 'r':
                out.push_back('\r');
                break;
            case 't':
                out.push_back('\t');
                break;
            case 'u': {
                uint16_t unit = 0;
                if (!parse_hex4(unit)) {
                    error_message = "invalid \\uXXXX escape in JSON string";
                    return false;
                }
                if (unit >= 0xDC00u && unit <= 0xDFFFu) {
                    error_message = "unexpected low UTF-16 surrogate in JSON string";
                    return false;
                }
                if (unit >= 0xD800u && unit <= 0xDBFFu) {
                    if (input_.size() - pos_ < 2u || input_[pos_] != '\\' ||
                        input_[pos_ + 1u] != 'u') {
                        error_message = "missing low UTF-16 surrogate in JSON string";
                        return false;
                    }
                    pos_ += 2u;
                    uint16_t low = 0;
                    if (!parse_hex4(low) || low < 0xDC00u || low > 0xDFFFu) {
                        error_message = "invalid low UTF-16 surrogate in JSON string";
                        return false;
                    }
                    const uint32_t codepoint =
                        0x10000u +
                        ((static_cast<uint32_t>(unit - 0xD800u) << 10u) |
                         static_cast<uint32_t>(low - 0xDC00u));
                    append_utf8(out, codepoint);
                } else {
                    append_utf8(out, static_cast<uint32_t>(unit));
                }
                break;
            }
            default:
                error_message = "invalid escape sequence in JSON string";
                return false;
            }
        }

        error_message = "unterminated JSON string";
        return false;
    }

    bool parse_number(JsonValue& out, std::string& error_message)
    {
        const std::size_t start = pos_;
        if (pos_ < input_.size() && input_[pos_] == '-')
            ++pos_;

        if (pos_ >= input_.size()) {
            error_message = "invalid JSON number";
            return false;
        }
        if (input_[pos_] == '0') {
            ++pos_;
        } else if (input_[pos_] >= '1' && input_[pos_] <= '9') {
            while (pos_ < input_.size() && is_ascii_digit(input_[pos_]))
                ++pos_;
        } else {
            error_message = "invalid JSON number";
            return false;
        }

        if (pos_ < input_.size() && input_[pos_] == '.') {
            ++pos_;
            if (pos_ >= input_.size() || !is_ascii_digit(input_[pos_])) {
                error_message = "invalid fractional JSON number";
                return false;
            }
            while (pos_ < input_.size() && is_ascii_digit(input_[pos_]))
                ++pos_;
        }

        if (pos_ < input_.size() && (input_[pos_] == 'e' || input_[pos_] == 'E')) {
            ++pos_;
            if (pos_ < input_.size() && (input_[pos_] == '+' || input_[pos_] == '-'))
                ++pos_;
            if (pos_ >= input_.size() || !is_ascii_digit(input_[pos_])) {
                error_message = "invalid exponent in JSON number";
                return false;
            }
            while (pos_ < input_.size() && is_ascii_digit(input_[pos_]))
                ++pos_;
        }

        out = JsonValue{};
        out.kind = JsonValue::Kind::number;
        out.str_val.assign(input_.substr(start, pos_ - start));
        return true;
    }

    bool parse_literal(std::string_view literal, JsonValue::Kind kind, bool bool_val,
                       JsonValue& out, std::string& error_message)
    {
        if (input_.size() - pos_ < literal.size() ||
            input_.substr(pos_, literal.size()) != literal) {
            error_message = "invalid JSON literal";
            return false;
        }
        pos_ += literal.size();
        out = JsonValue{};
        out.kind = kind;
        out.bool_val = bool_val;
        return true;
    }

    bool parse_array(JsonValue& out, std::size_t depth, std::string& error_message)
    {
        if (depth >= max_json_depth) {
            error_message = "JSON nesting depth limit exceeded";
            return false;
        }
        ++pos_; // consume '['
        out = JsonValue{};
        out.kind = JsonValue::Kind::array;

        skip_whitespace();
        if (pos_ < input_.size() && input_[pos_] == ']') {
            ++pos_;
            return true;
        }

        while (true) {
            JsonValue element;
            if (!parse_value(element, depth + 1u, error_message))
                return false;
            out.array().push_back(std::move(element));

            skip_whitespace();
            if (pos_ >= input_.size()) {
                error_message = "unterminated JSON array";
                return false;
            }
            if (input_[pos_] == ']') {
                ++pos_;
                return true;
            }
            if (input_[pos_] != ',') {
                error_message = "expected ',' or ']' in JSON array";
                return false;
            }
            ++pos_;
            skip_whitespace();
        }
    }

    bool parse_object(JsonValue& out, std::size_t depth, std::string& error_message)
    {
        if (depth >= max_json_depth) {
            error_message = "JSON nesting depth limit exceeded";
            return false;
        }
        ++pos_; // consume '{'
        out = JsonValue{};
        out.kind = JsonValue::Kind::object;

        skip_whitespace();
        if (pos_ < input_.size() && input_[pos_] == '}') {
            ++pos_;
            return true;
        }

        std::unordered_set<std::string> seen_keys;
        while (true) {
            std::string key;
            if (!parse_string(key, error_message))
                return false;

            if (!seen_keys.insert(key).second) {
                error_message = "duplicate JSON object key '" + key + "'";
                return false;
            }

            skip_whitespace();
            if (pos_ >= input_.size() || input_[pos_] != ':') {
                error_message = "expected ':' after JSON object key";
                return false;
            }
            ++pos_;
            skip_whitespace();

            JsonValue value;
            if (!parse_value(value, depth + 1u, error_message))
                return false;
            out.object().emplace_back(std::move(key), std::move(value));

            skip_whitespace();
            if (pos_ >= input_.size()) {
                error_message = "unterminated JSON object";
                return false;
            }
            if (input_[pos_] == '}') {
                ++pos_;
                return true;
            }
            if (input_[pos_] != ',') {
                error_message = "expected ',' or '}' in JSON object";
                return false;
            }
            ++pos_;
            skip_whitespace();
        }
    }

    bool parse_value(JsonValue& out, std::size_t depth, std::string& error_message)
    {
        if (++parsed_values_ > max_json_values) {
            error_message = "JSON value count limit exceeded";
            return false;
        }

        skip_whitespace();
        if (pos_ >= input_.size()) {
            error_message = "unexpected end of JSON input";
            return false;
        }

        const char ch = input_[pos_];
        if (ch == '{')
            return parse_object(out, depth, error_message);
        if (ch == '[')
            return parse_array(out, depth, error_message);
        if (ch == '"') {
            out = JsonValue{};
            out.kind = JsonValue::Kind::string;
            return parse_string(out.str_val, error_message);
        }
        if (ch == '-' || is_ascii_digit(ch))
            return parse_number(out, error_message);
        if (ch == 't')
            return parse_literal("true", JsonValue::Kind::boolean, true, out, error_message);
        if (ch == 'f')
            return parse_literal("false", JsonValue::Kind::boolean, false, out, error_message);
        if (ch == 'n')
            return parse_literal("null", JsonValue::Kind::null_value, false, out, error_message);

        error_message = "unexpected character in JSON document";
        return false;
    }

    std::string_view input_;
    std::size_t pos_ = 0;
    std::size_t parsed_values_ = 0;
};

const JsonValue* find_member(const JsonValue& object, std::string_view key) noexcept
{
    for (const auto& [name, value] : object.object()) {
        if (name == key)
            return &value;
    }
    return nullptr;
}

ProfileParseResult make_error(ProfileError error, std::string message)
{
    return ProfileParseResult{error, Profile{}, std::move(message)};
}

bool parse_positive_u32(std::string_view raw, uint32_t& out) noexcept
{
    if (raw.empty())
        return false;
    uint64_t value = 0;
    for (char ch : raw) {
        if (!is_ascii_digit(ch))
            return false;
        value = value * 10u + static_cast<uint64_t>(ch - '0');
        if (value > std::numeric_limits<uint32_t>::max())
            return false;
    }
    if (value == 0)
        return false;
    out = static_cast<uint32_t>(value);
    return true;
}

bool parse_hex_timestamp_u32(std::string_view raw, uint32_t& out) noexcept
{
    if (raw.size() < 3u || raw.size() > 10u || raw[0] != '0' || raw[1] != 'x')
        return false;
    uint64_t value = 0;
    for (std::size_t i = 2u; i < raw.size(); ++i) {
        const int digit = hex_digit_value(raw[i]);
        if (digit < 0)
            return false;
        value = (value << 4u) | static_cast<uint64_t>(digit);
        if (value > std::numeric_limits<uint32_t>::max())
            return false;
    }
    out = static_cast<uint32_t>(value);
    return true;
}

bool parse_nonzero_rva_u32(const JsonValue& val, uint32_t& out) noexcept;

// Parses a `locate` list (vise/code_locator.hpp) at `where`: 1 to
// locator_max_steps steps, each an object of name, scan or from, refs (1 or 2
// of {rel32, to}), rel32 or offset, and expect, that check_locator() accepts.
// Returns "" when it parsed, else the error, with `kind` set.
std::string parse_locator(const JsonValue& value,
                          const std::string& where,
                          std::vector<LocatorStep>& out,
                          ProfileError& kind)
{
    kind = ProfileError::invalid_field;
    out.clear();
    if (value.kind != JsonValue::Kind::array || value.array().empty() ||
        value.array().size() > locator_max_steps) {
        return "field '" + where + "' must be an array of 1 to " +
               std::to_string(locator_max_steps) + " steps";
    }
    for (std::size_t i = 0; i < value.array().size(); ++i) {
        const auto& item = value.array()[i];
        const std::string at = where + "[" + std::to_string(i) + "]";
        if (item.kind != JsonValue::Kind::object)
            return "field '" + at + "' must be an object";
        LocatorStep step{};
        for (const auto& [key, field] : item.object()) {
            const std::string name = at + "." + key;
            if (key == "name" || key == "scan" || key == "from" || key == "expect") {
                if (field.kind != JsonValue::Kind::string || field.str_val.empty() ||
                    field.str_val.size() > 2048u) {
                    return "field '" + name + "' must be a non-empty string";
                }
                std::string& text = key == "name"   ? step.name
                                    : key == "scan" ? step.scan
                                    : key == "from" ? step.from
                                                    : step.expect;
                text = field.str_val;
            } else if (key == "rel32" || key == "offset") {
                if (!parse_nonzero_rva_u32(field, key == "rel32" ? step.rel32 : step.offset)) {
                    return "field '" + name +
                           "' must be a non-zero 32-bit unsigned integer or 0x hex string";
                }
            } else if (key == "refs") {
                if (field.kind != JsonValue::Kind::array || field.array().empty() ||
                    field.array().size() > step.refs.size()) {
                    return "field '" + name + "' must be an array of 1 or 2 refs";
                }
                for (std::size_t r = 0; r < field.array().size(); ++r) {
                    const auto& ref_val = field.array()[r];
                    const std::string ref_at = name + "[" + std::to_string(r) + "]";
                    const auto* rel_val = ref_val.kind == JsonValue::Kind::object
                                              ? find_member(ref_val, "rel32")
                                              : nullptr;
                    const auto* to_val = ref_val.kind == JsonValue::Kind::object
                                             ? find_member(ref_val, "to")
                                             : nullptr;
                    if (!rel_val || !to_val || ref_val.object().size() != 2u ||
                        !parse_nonzero_rva_u32(*rel_val, step.refs[r].rel32) ||
                        to_val->kind != JsonValue::Kind::string || to_val->str_val.empty()) {
                        return "field '" + ref_at +
                               "' must be {\"rel32\": non-zero offset, \"to\": step name}";
                    }
                    step.refs[r].to = to_val->str_val;
                }
            } else {
                kind = ProfileError::unknown_field;
                return "unknown field '" + name + "'";
            }
        }
        out.push_back(std::move(step));
    }
    if (const std::string problem = check_locator(out); !problem.empty())
        return "field '" + where + "': " + problem;
    return {};
}

bool locator_has_step(const std::vector<LocatorStep>& steps, std::string_view name) noexcept
{
    return std::any_of(steps.begin(), steps.end(),
                       [&](const LocatorStep& step) { return step.name == name; });
}

bool parse_nonzero_rva_u32(const JsonValue& val, uint32_t& out) noexcept
{
    if (val.kind == JsonValue::Kind::number)
        return parse_positive_u32(val.str_val, out);
    if (val.kind == JsonValue::Kind::string) {
        if (val.str_val.size() < 3u || val.str_val.size() > 10u)
            return false;
        uint32_t parsed = 0;
        if (!parse_hex_timestamp_u32(val.str_val, parsed) || parsed == 0u)
            return false;
        out = parsed;
        return true;
    }
    return false;
}

bool parse_hex_byte_sequence(std::string_view text, std::vector<uint8_t>& out)
{
    out.clear();
    std::size_t pos = 0;
    while (pos < text.size()) {
        while (pos < text.size() && (text[pos] == ' ' || text[pos] == '\t'))
            ++pos;
        if (pos >= text.size())
            break;

        const std::size_t token_start = pos;
        while (pos < text.size() && text[pos] != ' ' && text[pos] != '\t')
            ++pos;
        const std::string_view token = text.substr(token_start, pos - token_start);
        if (token.size() != 2u)
            return false;

        const int hi = hex_digit_value(token[0]);
        const int lo = hex_digit_value(token[1]);
        if (hi < 0 || lo < 0)
            return false;
        out.push_back(static_cast<uint8_t>((hi << 4) | lo));
    }
    return !out.empty();
}

bool is_valid_sha256(std::string_view sha256) noexcept
{
    if (sha256.size() != 64u)
        return false;
    for (char ch : sha256) {
        if (!is_lowercase_hex(ch))
            return false;
    }
    return true;
}

uint16_t read_le16(std::span<const std::byte> bytes, std::size_t offset) noexcept
{
    return static_cast<uint16_t>(
        static_cast<uint16_t>(std::to_integer<uint8_t>(bytes[offset])) |
        static_cast<uint16_t>(
            static_cast<uint16_t>(std::to_integer<uint8_t>(bytes[offset + 1u])) << 8u));
}

uint32_t read_le32(std::span<const std::byte> bytes, std::size_t offset) noexcept
{
    return static_cast<uint32_t>(std::to_integer<uint8_t>(bytes[offset])) |
           (static_cast<uint32_t>(std::to_integer<uint8_t>(bytes[offset + 1u])) << 8u) |
           (static_cast<uint32_t>(std::to_integer<uint8_t>(bytes[offset + 2u])) << 16u) |
           (static_cast<uint32_t>(std::to_integer<uint8_t>(bytes[offset + 3u])) << 24u);
}

char8_t ascii_lower_u8(char8_t ch) noexcept
{
    if (ch >= u8'A' && ch <= u8'Z')
        return static_cast<char8_t>(ch - u8'A' + u8'a');
    return ch;
}

bool equals_ignore_ascii_case_u8(std::u8string_view lhs, std::u8string_view rhs) noexcept
{
    if (lhs.size() != rhs.size())
        return false;
    for (std::size_t i = 0; i < lhs.size(); ++i) {
        if (ascii_lower_u8(lhs[i]) != ascii_lower_u8(rhs[i]))
            return false;
    }
    return true;
}

bool starts_with_ignore_ascii_case_u8(std::u8string_view text, std::u8string_view prefix) noexcept
{
    if (text.size() < prefix.size())
        return false;
    return equals_ignore_ascii_case_u8(text.substr(0u, prefix.size()), prefix);
}

bool ends_with_ignore_ascii_case_u8(std::u8string_view text, std::u8string_view suffix) noexcept
{
    if (text.size() < suffix.size())
        return false;
    return equals_ignore_ascii_case_u8(text.substr(text.size() - suffix.size()), suffix);
}

bool has_json_extension_u8(const std::filesystem::path& path)
{
    return equals_ignore_ascii_case_u8(path.extension().u8string(), u8".json");
}

bool read_profile_file_bytes(const std::filesystem::path& path,
                             std::string& out_contents,
                             std::string& out_error)
{
#if !defined(_WIN32)
    struct ScopedFd {
        int fd = -1;
        ~ScopedFd() noexcept
        {
            if (fd >= 0)
                ::close(fd);
        }
    };

    ScopedFd file{::open(path.c_str(), O_RDONLY | O_NOFOLLOW | O_NONBLOCK | O_CLOEXEC)};
    if (file.fd < 0) {
        if (errno == ELOOP) {
            out_error = "profile path must not be a symlink";
        } else if (errno == EISDIR) {
            out_error = "profile path is a directory";
        } else {
            out_error = "failed to open profile file";
        }
        return false;
    }

    struct stat st{};
    if (::fstat(file.fd, &st) != 0) {
        out_error = "failed to inspect profile file";
        return false;
    }
    if (S_ISDIR(st.st_mode)) {
        out_error = "profile path is a directory";
        return false;
    }
    if (!S_ISREG(st.st_mode)) {
        out_error = "profile path must be a regular file";
        return false;
    }

    out_contents.clear();
    std::array<char, 4096> buffer{};
    while (true) {
        const ssize_t n = ::read(file.fd, buffer.data(), buffer.size());
        if (n > 0) {
            const auto chunk_size = static_cast<std::size_t>(n);
            if (out_contents.size() > max_profile_json_bytes - chunk_size) {
                out_error = "profile file exceeds maximum supported size";
                return false;
            }
            out_contents.append(buffer.data(), chunk_size);
        } else if (n == 0) {
            break;
        } else if (errno == EINTR) {
            continue;
        } else {
            out_error = "failed to read profile file";
            return false;
        }
    }

    return true;
#else
    std::error_code ec;
    const auto status = std::filesystem::symlink_status(path, ec);
    if (ec) {
        out_error = "failed to open profile file";
        return false;
    }
    if (std::filesystem::is_directory(status)) {
        out_error = "profile path is a directory";
        return false;
    }
    if (std::filesystem::is_symlink(status)) {
        out_error = "profile path must not be a symlink";
        return false;
    }
    if (!std::filesystem::is_regular_file(status)) {
        out_error = "profile path must be a regular file";
        return false;
    }

    std::ifstream stream(path, std::ios::in | std::ios::binary);
    if (!stream.is_open()) {
        out_error = "failed to open profile file";
        return false;
    }

    out_contents.clear();
    std::array<char, 4096> buffer{};
    while (stream) {
        stream.read(buffer.data(), static_cast<std::streamsize>(buffer.size()));
        const std::streamsize count = stream.gcount();
        if (count > 0) {
            const auto chunk_size = static_cast<std::size_t>(count);
            if (out_contents.size() > max_profile_json_bytes - chunk_size) {
                out_error = "profile file exceeds maximum supported size";
                return false;
            }
            out_contents.append(buffer.data(), chunk_size);
        }
    }

    if (stream.bad()) {
        out_error = "failed to read profile file";
        return false;
    }

    return true;
#endif
}

} // namespace

ProfileParseResult parse_profile_json(std::string_view json_text)
{
    JsonValue root;
    std::string parse_error;
    JsonParser parser(json_text);
    if (!parser.parse(root, parse_error))
        return make_error(ProfileError::json_syntax, std::move(parse_error));

    if (root.kind != JsonValue::Kind::object)
        return make_error(ProfileError::invalid_schema, "profile root JSON value must be an object");

    if (const auto* schema_val = find_member(root, "schema")) {
        if (schema_val->kind != JsonValue::Kind::string || schema_val->str_val != expected_schema) {
            return make_error(ProfileError::invalid_schema,
                              "profile schema must be 'vise.profile.v1'");
        }
    }

    static constexpr std::array<std::string_view, 11> allowed_top_level = {
        "schema",
        "build",
        "executable",
        "sha256",
        "pe_image_size",
        "coff_timestamp",
        "validation",
        "host",
        "capabilities",
        "notes",
        "hooks",
    };

    for (const auto& entry : root.object()) {
        if (std::find(allowed_top_level.begin(), allowed_top_level.end(), entry.first) ==
            allowed_top_level.end()) {
            return make_error(ProfileError::unknown_field,
                              "unknown profile field '" + entry.first + "'");
        }
    }

    static constexpr std::array<std::string_view, 9> required_top_level = {
        "schema",
        "build",
        "executable",
        "sha256",
        "pe_image_size",
        "coff_timestamp",
        "validation",
        "host",
        "capabilities",
    };

    for (const std::string_view key : required_top_level) {
        if (!find_member(root, key)) {
            return make_error(ProfileError::missing_field,
                              "missing required profile field '" + std::string(key) + "'");
        }
    }

    Profile profile{};
    profile.schema = std::string(expected_schema);

    const auto* build_val = find_member(root, "build");
    if (build_val->kind != JsonValue::Kind::string || build_val->str_val.empty())
        return make_error(ProfileError::invalid_field, "field 'build' must be a non-empty string");
    profile.build = build_val->str_val;

    const auto* executable_val = find_member(root, "executable");
    if (executable_val->kind != JsonValue::Kind::string || executable_val->str_val.empty()) {
        return make_error(ProfileError::invalid_field,
                          "field 'executable' must be a non-empty string");
    }
    profile.executable = executable_val->str_val;

    const auto* sha256_val = find_member(root, "sha256");
    if (sha256_val->kind != JsonValue::Kind::string || !is_valid_sha256(sha256_val->str_val)) {
        return make_error(ProfileError::invalid_field,
                          "field 'sha256' must be a 64-character lowercase hex string");
    }
    profile.sha256 = sha256_val->str_val;

    const auto* size_val = find_member(root, "pe_image_size");
    if (size_val->kind != JsonValue::Kind::number ||
        !parse_positive_u32(size_val->str_val, profile.pe_image_size)) {
        return make_error(ProfileError::invalid_field,
                          "field 'pe_image_size' must be a positive 32-bit integer");
    }

    const auto* timestamp_val = find_member(root, "coff_timestamp");
    if (timestamp_val->kind != JsonValue::Kind::string ||
        !parse_hex_timestamp_u32(timestamp_val->str_val, profile.coff_timestamp)) {
        return make_error(ProfileError::invalid_field,
                          "field 'coff_timestamp' must be a 0x-prefixed 32-bit hex string");
    }

    const auto* validation_val = find_member(root, "validation");
    if (validation_val->kind != JsonValue::Kind::object)
        return make_error(ProfileError::invalid_field, "field 'validation' must be an object");

    for (const auto& entry : validation_val->object()) {
        if (entry.first != "identity" && entry.first != "integration") {
            return make_error(ProfileError::unknown_field,
                              "unknown field 'validation." + entry.first + "'");
        }
    }

    const auto* identity_val = find_member(*validation_val, "identity");
    if (!identity_val)
        return make_error(ProfileError::missing_field, "missing required field 'validation.identity'");
    if (identity_val->kind != JsonValue::Kind::string) {
        return make_error(ProfileError::invalid_field,
                          "field 'validation.identity' must be a string");
    }
    if (identity_val->str_val == "local_file_verified") {
        profile.identity_verified = true;
    } else if (identity_val->str_val == "unverified") {
        profile.identity_verified = false;
    } else {
        return make_error(ProfileError::invalid_field,
                          "invalid value for 'validation.identity': '" + identity_val->str_val +
                              "'");
    }

    const auto* integration_val = find_member(*validation_val, "integration");
    if (!integration_val) {
        return make_error(ProfileError::missing_field,
                          "missing required field 'validation.integration'");
    }
    if (integration_val->kind != JsonValue::Kind::string) {
        return make_error(ProfileError::invalid_field,
                          "field 'validation.integration' must be a string");
    }
    if (integration_val->str_val == "verified") {
        profile.integration_verified = true;
    } else if (integration_val->str_val == "not_verified") {
        profile.integration_verified = false;
    } else {
        return make_error(ProfileError::invalid_field,
                          "invalid value for 'validation.integration': '" +
                              integration_val->str_val + "'");
    }

    const auto* host_val = find_member(root, "host");
    if (host_val->kind != JsonValue::Kind::object)
        return make_error(ProfileError::invalid_field, "field 'host' must be an object");

    for (const auto& entry : host_val->object()) {
        if (entry.first != "adapter" && entry.first != "approved_runner_builds") {
            return make_error(ProfileError::unknown_field,
                              "unknown field 'host." + entry.first + "'");
        }
    }

    const auto* adapter_val = find_member(*host_val, "adapter");
    if (!adapter_val)
        return make_error(ProfileError::missing_field, "missing required field 'host.adapter'");
    if (adapter_val->kind == JsonValue::Kind::null_value) {
        profile.adapter = std::nullopt;
    } else if (adapter_val->kind == JsonValue::Kind::string) {
        profile.adapter = adapter_val->str_val;
    } else {
        return make_error(ProfileError::invalid_field,
                          "field 'host.adapter' must be a string or null");
    }

    const auto* runners_val = find_member(*host_val, "approved_runner_builds");
    if (!runners_val) {
        return make_error(ProfileError::missing_field,
                          "missing required field 'host.approved_runner_builds'");
    }
    if (runners_val->kind != JsonValue::Kind::array) {
        return make_error(ProfileError::invalid_field,
                          "field 'host.approved_runner_builds' must be an array");
    }
    profile.approved_runner_builds.reserve(runners_val->array().size());
    for (const auto& item : runners_val->array()) {
        if (item.kind != JsonValue::Kind::string || item.str_val.empty()) {
            return make_error(ProfileError::invalid_field,
                              "field 'host.approved_runner_builds' entries must be non-empty strings");
        }
        profile.approved_runner_builds.push_back(item.str_val);
    }

    const auto* capabilities_val = find_member(root, "capabilities");
    if (capabilities_val->kind != JsonValue::Kind::array)
        return make_error(ProfileError::invalid_field, "field 'capabilities' must be an array");

    std::set<std::string_view> seen_capabilities;
    profile.capabilities.reserve(capabilities_val->array().size());
    for (const auto& item : capabilities_val->array()) {
        if (item.kind != JsonValue::Kind::string || item.str_val.empty()) {
            return make_error(ProfileError::invalid_field,
                              "field 'capabilities' entries must be non-empty strings");
        }
        if (!seen_capabilities.insert(item.str_val).second) {
            return make_error(ProfileError::invalid_field,
                              "duplicate capability '" + item.str_val + "'");
        }
        profile.capabilities.push_back(item.str_val);
    }

    if (const auto* notes_val = find_member(root, "notes")) {
        if (notes_val->kind != JsonValue::Kind::string)
            return make_error(ProfileError::invalid_field, "field 'notes' must be a string");
        profile.notes = notes_val->str_val;
    }

    if (const auto* hooks_val = find_member(root, "hooks")) {
        if (hooks_val->kind != JsonValue::Kind::object)
            return make_error(ProfileError::invalid_field, "field 'hooks' must be an object");

        for (const auto& entry : hooks_val->object()) {
            if (entry.first == "ped_spawn" || entry.first == "hud_hint" || entry.first == "interaction_text" ||
                entry.first == "text_labels" || entry.first == "text_messages" ||
                entry.first == "outfit_collections" || entry.first == "model_outfits" ||
                entry.first == "outfit_items" || entry.first == "vehicle_create" ||
                entry.first == "timecycle_vars" ||
                entry.first == "game_watchdog" || entry.first == "objective_text" ||
                entry.first == "native_watch")
                continue;
            if (entry.first != "script_tick" && entry.first != "script_context") {
                return make_error(ProfileError::unknown_field,
                                  "unknown field 'hooks." + entry.first + "'");
            }
        }

        if (const auto* ped = find_member(*hooks_val, "ped_spawn")) {
            if (ped->kind != JsonValue::Kind::object)
                return make_error(ProfileError::invalid_field, "hooks.ped_spawn must be an object");
            const auto* locate = find_member(*ped, "locate");
            if (!locate)
                return make_error(ProfileError::missing_field, "hooks.ped_spawn needs locate");
            if (ped->object().size() != 1u)
                return make_error(ProfileError::unknown_field, "unknown field in hooks.ped_spawn");
            ProfileError kind = ProfileError::none;
            const auto problem = parse_locator(*locate, "hooks.ped_spawn.locate", profile.ped_spawn, kind);
            if (!problem.empty())
                return make_error(kind, problem);
            for (const char* name : {"pin_task", "unpin_task", "release_handle"}) {
                if (!locator_has_step(profile.ped_spawn, name))
                    return make_error(ProfileError::missing_field,
                                      std::string("hooks.ped_spawn.locate needs ") + name);
            }
        }

        if (const auto* st_val = find_member(*hooks_val, "script_tick")) {
            if (st_val->kind != JsonValue::Kind::object) {
                return make_error(ProfileError::invalid_field,
                                  "field 'hooks.script_tick' must be an object");
            }

            for (const auto& entry : st_val->object()) {
                if (entry.first != "rva" && entry.first != "prologue" &&
                    entry.first != "patch_len") {
                    return make_error(ProfileError::unknown_field,
                                      "unknown field 'hooks.script_tick." + entry.first + "'");
                }
            }

            const auto* rva_val = find_member(*st_val, "rva");
            if (!rva_val) {
                return make_error(ProfileError::missing_field,
                                  "missing required field 'hooks.script_tick.rva'");
            }
            const auto* prologue_val = find_member(*st_val, "prologue");
            if (!prologue_val) {
                return make_error(ProfileError::missing_field,
                                  "missing required field 'hooks.script_tick.prologue'");
            }
            const auto* patch_len_val = find_member(*st_val, "patch_len");
            if (!patch_len_val) {
                return make_error(ProfileError::missing_field,
                                  "missing required field 'hooks.script_tick.patch_len'");
            }

            ScriptTickHook hook{};
            if (!parse_nonzero_rva_u32(*rva_val, hook.rva)) {
                return make_error(
                    ProfileError::invalid_field,
                    "field 'hooks.script_tick.rva' must be a non-zero 32-bit unsigned integer or 0x hex string");
            }

            if (patch_len_val->kind != JsonValue::Kind::number ||
                !parse_positive_u32(patch_len_val->str_val, hook.patch_len) ||
                hook.patch_len < 14u || hook.patch_len > 64u) {
                return make_error(
                    ProfileError::invalid_field,
                    "field 'hooks.script_tick.patch_len' must be an integer between 14 and 64");
            }

            if (prologue_val->kind != JsonValue::Kind::string ||
                !parse_hex_byte_sequence(prologue_val->str_val, hook.prologue) ||
                hook.prologue.size() != static_cast<std::size_t>(hook.patch_len)) {
                return make_error(
                    ProfileError::invalid_field,
                    "field 'hooks.script_tick.prologue' must be space-separated hex bytes matching patch_len");
            }

            profile.script_tick = std::move(hook);
        }

        if (const auto* sc_val = find_member(*hooks_val, "script_context");
            sc_val && sc_val->kind == JsonValue::Kind::object && find_member(*sc_val, "locate")) {
            for (const auto& entry : sc_val->object()) {
                if (entry.first != "locate") {
                    return make_error(ProfileError::unknown_field,
                                      "unknown field 'hooks.script_context." + entry.first +
                                          "' (locate takes the place of rva and prologue)");
                }
            }
            ScriptContextProbe probe{};
            ProfileError kind = ProfileError::none;
            if (const std::string problem = parse_locator(*find_member(*sc_val, "locate"),
                                                          "hooks.script_context.locate",
                                                          probe.locate, kind);
                !problem.empty()) {
                return make_error(kind, problem);
            }
            if (!locator_has_step(probe.locate, script_context_locate_step)) {
                return make_error(ProfileError::missing_field,
                                  "'hooks.script_context.locate' needs a step named 'function'");
            }
            profile.script_context = std::move(probe);
        } else if (sc_val) {
            if (sc_val->kind != JsonValue::Kind::object) {
                return make_error(ProfileError::invalid_field,
                                  "field 'hooks.script_context' must be an object");
            }

            for (const auto& entry : sc_val->object()) {
                if (entry.first != "rva" && entry.first != "prologue") {
                    return make_error(ProfileError::unknown_field,
                                      "unknown field 'hooks.script_context." + entry.first + "'");
                }
            }

            const auto* rva_val = find_member(*sc_val, "rva");
            if (!rva_val) {
                return make_error(ProfileError::missing_field,
                                  "missing required field 'hooks.script_context.rva'");
            }
            const auto* prologue_val = find_member(*sc_val, "prologue");
            if (!prologue_val) {
                return make_error(ProfileError::missing_field,
                                  "missing required field 'hooks.script_context.prologue'");
            }

            ScriptContextProbe probe{};
            if (!parse_nonzero_rva_u32(*rva_val, probe.rva)) {
                return make_error(
                    ProfileError::invalid_field,
                    "field 'hooks.script_context.rva' must be a non-zero 32-bit unsigned integer or 0x hex string");
            }

            // At least 8 bytes, so a stray match is unlikely; at most 64.
            if (prologue_val->kind != JsonValue::Kind::string ||
                !parse_hex_byte_sequence(prologue_val->str_val, probe.prologue) ||
                probe.prologue.size() < 8u || probe.prologue.size() > 64u) {
                return make_error(
                    ProfileError::invalid_field,
                    "field 'hooks.script_context.prologue' must be 8 to 64 space-separated hex bytes");
            }

            profile.script_context = std::move(probe);
        }

        if (const auto* hh_val = find_member(*hooks_val, "hud_hint");
            hh_val && hh_val->kind == JsonValue::Kind::object && find_member(*hh_val, "locate")) {
            for (const auto& entry : hh_val->object()) {
                if (entry.first != "locate") {
                    return make_error(ProfileError::unknown_field,
                                      "unknown field 'hooks.hud_hint." + entry.first +
                                          "' (locate takes the place of addresses and code_checks)");
                }
            }
            HudHintHook hint{};
            ProfileError kind = ProfileError::none;
            if (const std::string problem = parse_locator(*find_member(*hh_val, "locate"),
                                                          "hooks.hud_hint.locate", hint.locate, kind);
                !problem.empty()) {
                return make_error(kind, problem);
            }
            for (const char* field : {"native_lock", "lock", "unlock", "message_manager", "allocate",
                                      "base_init", "part_init", "set_string", "post", "vtable",
                                      "vtable2"}) {
                if (!locator_has_step(hint.locate, field)) {
                    return make_error(ProfileError::missing_field,
                                      std::string("'hooks.hud_hint.locate' needs a step named '") +
                                          field + "'");
                }
            }
            profile.hud_hint = std::move(hint);
        } else if (hh_val) {
            if (hh_val->kind != JsonValue::Kind::object) {
                return make_error(ProfileError::invalid_field,
                                  "field 'hooks.hud_hint' must be an object");
            }
            for (const auto& entry : hh_val->object()) {
                if (entry.first != "addresses" && entry.first != "code_checks") {
                    return make_error(ProfileError::unknown_field,
                                      "unknown field 'hooks.hud_hint." + entry.first + "'");
                }
            }
            const auto* addresses_val = find_member(*hh_val, "addresses");
            const auto* checks_val = find_member(*hh_val, "code_checks");
            if (!addresses_val || !checks_val) {
                return make_error(ProfileError::missing_field,
                                  "'hooks.hud_hint' needs addresses and code_checks");
            }

            HudHintHook hint{};
            struct AddressField {
                const char* name;
                uint32_t HudHintHook::*member;
            };
            static constexpr AddressField address_fields[] = {
                {"native_lock", &HudHintHook::native_lock},
                {"lock", &HudHintHook::lock},
                {"unlock", &HudHintHook::unlock},
                {"message_manager", &HudHintHook::message_manager},
                {"allocate", &HudHintHook::allocate},
                {"base_init", &HudHintHook::base_init},
                {"part_init", &HudHintHook::part_init},
                {"set_string", &HudHintHook::set_string},
                {"post", &HudHintHook::post},
                {"vtable", &HudHintHook::vtable},
                {"vtable2", &HudHintHook::vtable2},
            };
            if (addresses_val->kind != JsonValue::Kind::object) {
                return make_error(ProfileError::invalid_field,
                                  "field 'hooks.hud_hint.addresses' must be an object");
            }
            for (const auto& entry : addresses_val->object()) {
                const bool known = std::any_of(
                    std::begin(address_fields), std::end(address_fields),
                    [&](const AddressField& f) { return entry.first == f.name; });
                if (!known) {
                    return make_error(ProfileError::unknown_field,
                                      "unknown field 'hooks.hud_hint.addresses." + entry.first + "'");
                }
            }
            for (const auto& field : address_fields) {
                const std::string where = std::string("hooks.hud_hint.addresses.") + field.name;
                const auto* val = find_member(*addresses_val, field.name);
                if (!val)
                    return make_error(ProfileError::missing_field,
                                      "missing required field '" + where + "'");
                if (!parse_nonzero_rva_u32(*val, hint.*(field.member))) {
                    return make_error(
                        ProfileError::invalid_field,
                        "field '" + where +
                            "' must be a non-zero 32-bit unsigned integer or 0x hex string");
                }
            }

            if (checks_val->kind != JsonValue::Kind::array || checks_val->array().empty() ||
                checks_val->array().size() > 16u) {
                return make_error(ProfileError::invalid_field,
                                  "field 'hooks.hud_hint.code_checks' must be an array of 1 to 16 checks");
            }
            for (std::size_t i = 0; i < checks_val->array().size(); ++i) {
                const auto& item = checks_val->array()[i];
                const std::string where = "hooks.hud_hint.code_checks[" + std::to_string(i) + "]";
                if (item.kind != JsonValue::Kind::object) {
                    return make_error(ProfileError::invalid_field,
                                      "field '" + where + "' must be an object");
                }
                for (const auto& entry : item.object()) {
                    if (entry.first != "rva" && entry.first != "bytes") {
                        return make_error(ProfileError::unknown_field,
                                          "unknown field '" + where + "." + entry.first + "'");
                    }
                }
                const auto* rva_val = find_member(item, "rva");
                const auto* bytes_val = find_member(item, "bytes");
                if (!rva_val || !bytes_val) {
                    return make_error(ProfileError::missing_field,
                                      "'" + where + "' needs rva and bytes");
                }
                CodeCheck check{};
                if (!parse_nonzero_rva_u32(*rva_val, check.rva)) {
                    return make_error(
                        ProfileError::invalid_field,
                        "field '" + where +
                            ".rva' must be a non-zero 32-bit unsigned integer or 0x hex string");
                }
                if (bytes_val->kind != JsonValue::Kind::string ||
                    !parse_hex_byte_sequence(bytes_val->str_val, check.bytes) ||
                    check.bytes.size() < 8u || check.bytes.size() > 256u) {
                    return make_error(ProfileError::invalid_field,
                                      "field '" + where +
                                          ".bytes' must be 8 to 256 space-separated hex bytes");
                }
                hint.code_checks.push_back(std::move(check));
            }
            profile.hud_hint = std::move(hint);
        }

        if (const auto* it_val = find_member(*hooks_val, "interaction_text")) {
            if (it_val->kind != JsonValue::Kind::object) {
                return make_error(ProfileError::invalid_field,
                                  "field 'hooks.interaction_text' must be an object");
            }
            for (const auto& entry : it_val->object()) {
                if (entry.first != "locate") {
                    return make_error(ProfileError::unknown_field,
                                      "unknown field 'hooks.interaction_text." + entry.first + "'");
                }
            }
            const auto* locate_val = find_member(*it_val, "locate");
            if (!locate_val) {
                return make_error(ProfileError::missing_field,
                                  "'hooks.interaction_text' needs locate");
            }
            InteractionTextHook text{};
            ProfileError kind = ProfileError::none;
            if (const std::string problem = parse_locator(*locate_val, "hooks.interaction_text.locate",
                                                          text.locate, kind);
                !problem.empty()) {
                return make_error(kind, problem);
            }
            for (const char* field : {"native_lock", "lock", "unlock", "set_text"}) {
                if (!locator_has_step(text.locate, field)) {
                    return make_error(ProfileError::missing_field,
                                      std::string("'hooks.interaction_text.locate' needs a step named '") +
                                          field + "'");
                }
            }
            profile.interaction_text = std::move(text);
        }

        if (const auto* tl_val = find_member(*hooks_val, "text_labels")) {
            if (tl_val->kind != JsonValue::Kind::object) {
                return make_error(ProfileError::invalid_field,
                                  "field 'hooks.text_labels' must be an object");
            }
            for (const auto& entry : tl_val->object()) {
                if (entry.first != "locate") {
                    return make_error(ProfileError::unknown_field,
                                      "unknown field 'hooks.text_labels." + entry.first + "'");
                }
            }
            const auto* locate_val = find_member(*tl_val, "locate");
            if (!locate_val) {
                return make_error(ProfileError::missing_field, "'hooks.text_labels' needs locate");
            }
            TextLabelsHook labels{};
            ProfileError kind = ProfileError::none;
            if (const std::string problem = parse_locator(*locate_val, "hooks.text_labels.locate",
                                                          labels.locate, kind);
                !problem.empty()) {
                return make_error(kind, problem);
            }
            for (const char* field : {"text_lock", "lock", "unlock", "find_entry", "get_words"}) {
                if (!locator_has_step(labels.locate, field)) {
                    return make_error(ProfileError::missing_field,
                                      std::string("'hooks.text_labels.locate' needs a step named '") +
                                          field + "'");
                }
            }
            profile.text_labels = std::move(labels);
        }

        if (const auto* tm_val = find_member(*hooks_val, "text_messages")) {
            if (tm_val->kind != JsonValue::Kind::object) {
                return make_error(ProfileError::invalid_field,
                                  "field 'hooks.text_messages' must be an object");
            }
            for (const auto& entry : tm_val->object()) {
                if (entry.first != "locate") {
                    return make_error(ProfileError::unknown_field,
                                      "unknown field 'hooks.text_messages." + entry.first + "'");
                }
            }
            const auto* locate_val = find_member(*tm_val, "locate");
            if (!locate_val) {
                return make_error(ProfileError::missing_field, "'hooks.text_messages' needs locate");
            }
            TextMessagesHook messages{};
            ProfileError kind = ProfileError::none;
            if (const std::string problem = parse_locator(*locate_val, "hooks.text_messages.locate",
                                                          messages.locate, kind);
                !problem.empty()) {
                return make_error(kind, problem);
            }
            for (const char* field : {"tables", "array_type", "heap_base", "young_base", "card_table",
                                      "heaps", "enter_heap", "leave_heap", "new_array",
                                      "new_object", "lock_heap", "unlock_heap"}) {
                if (!locator_has_step(messages.locate, field)) {
                    return make_error(ProfileError::missing_field,
                                      std::string("'hooks.text_messages.locate' needs a step named '") +
                                          field + "'");
                }
            }
            profile.text_messages = std::move(messages);
        }

        if (const auto* oc_val = find_member(*hooks_val, "outfit_collections")) {
            if (oc_val->kind != JsonValue::Kind::object) {
                return make_error(ProfileError::invalid_field,
                                  "field 'hooks.outfit_collections' must be an object");
            }
            for (const auto& entry : oc_val->object()) {
                if (entry.first != "locate") {
                    return make_error(ProfileError::unknown_field,
                                      "unknown field 'hooks.outfit_collections." + entry.first +
                                          "'");
                }
            }
            const auto* locate_val = find_member(*oc_val, "locate");
            if (!locate_val) {
                return make_error(ProfileError::missing_field,
                                  "'hooks.outfit_collections' needs locate");
            }
            OutfitCollectionsHook outfits{};
            ProfileError kind = ProfileError::none;
            if (const std::string problem = parse_locator(*locate_val,
                                                          "hooks.outfit_collections.locate",
                                                          outfits.locate, kind);
                !problem.empty()) {
                return make_error(kind, problem);
            }
            if (!locator_has_step(outfits.locate, "request")) {
                return make_error(ProfileError::missing_field,
                                  "'hooks.outfit_collections.locate' needs a step named 'request'");
            }
            profile.outfit_collections = std::move(outfits);
        }

        if (const auto* mo_val = find_member(*hooks_val, "model_outfits")) {
            if (mo_val->kind != JsonValue::Kind::object) {
                return make_error(ProfileError::invalid_field,
                                  "field 'hooks.model_outfits' must be an object");
            }
            for (const auto& entry : mo_val->object()) {
                if (entry.first != "locate") {
                    return make_error(ProfileError::unknown_field,
                                      "unknown field 'hooks.model_outfits." + entry.first + "'");
                }
            }
            const auto* locate_val = find_member(*mo_val, "locate");
            if (!locate_val) {
                return make_error(ProfileError::missing_field,
                                  "'hooks.model_outfits' needs locate");
            }
            ModelOutfitsHook model_outfits{};
            ProfileError kind = ProfileError::none;
            if (const std::string problem = parse_locator(*locate_val, "hooks.model_outfits.locate",
                                                          model_outfits.locate, kind);
                !problem.empty()) {
                return make_error(kind, problem);
            }
            for (const char* field : {"outfits", "outfit_id", "request"}) {
                if (!locator_has_step(model_outfits.locate, field)) {
                    return make_error(ProfileError::missing_field,
                                      std::string("'hooks.model_outfits.locate' needs a step named '") +
                                          field + "'");
                }
            }
            profile.model_outfits = std::move(model_outfits);
        }

        if (const auto* oi_val = find_member(*hooks_val, "outfit_items")) {
            if (oi_val->kind != JsonValue::Kind::object) {
                return make_error(ProfileError::invalid_field,
                                  "field 'hooks.outfit_items' must be an object");
            }
            for (const auto& entry : oi_val->object()) {
                if (entry.first != "locate") {
                    return make_error(ProfileError::unknown_field,
                                      "unknown field 'hooks.outfit_items." + entry.first + "'");
                }
            }
            const auto* locate_val = find_member(*oi_val, "locate");
            if (!locate_val) {
                return make_error(ProfileError::missing_field,
                                  "'hooks.outfit_items' needs locate");
            }
            OutfitItemsHook outfit_items{};
            ProfileError kind = ProfileError::none;
            if (const std::string problem = parse_locator(*locate_val, "hooks.outfit_items.locate",
                                                          outfit_items.locate, kind);
                !problem.empty()) {
                return make_error(kind, problem);
            }
            for (const char* field : {"lock", "enter", "leave", "record"}) {
                if (!locator_has_step(outfit_items.locate, field)) {
                    return make_error(ProfileError::missing_field,
                                      std::string("'hooks.outfit_items.locate' needs a step named '") +
                                          field + "'");
                }
            }
            profile.outfit_items = std::move(outfit_items);
        }

        if (const auto* vc_val = find_member(*hooks_val, "vehicle_create")) {
            if (vc_val->kind != JsonValue::Kind::object) {
                return make_error(ProfileError::invalid_field,
                                  "field 'hooks.vehicle_create' must be an object");
            }
            for (const auto& entry : vc_val->object()) {
                if (entry.first != "locate") {
                    return make_error(ProfileError::unknown_field,
                                      "unknown field 'hooks.vehicle_create." + entry.first + "'");
                }
            }
            const auto* locate_val = find_member(*vc_val, "locate");
            if (!locate_val) {
                return make_error(ProfileError::missing_field,
                                  "'hooks.vehicle_create' needs locate");
            }
            VehicleCreateHook vehicles{};
            ProfileError kind = ProfileError::none;
            if (const std::string problem = parse_locator(*locate_val,
                                                          "hooks.vehicle_create.locate",
                                                          vehicles.locate, kind);
                !problem.empty()) {
                return make_error(kind, problem);
            }
            if (!locator_has_step(vehicles.locate, "submit")) {
                return make_error(ProfileError::missing_field,
                                  "'hooks.vehicle_create.locate' needs a step named 'submit'");
            }
            profile.vehicle_create = std::move(vehicles);
        }

        if (const auto* gw_val = find_member(*hooks_val, "game_watchdog")) {
            if (gw_val->kind != JsonValue::Kind::object) {
                return make_error(ProfileError::invalid_field,
                                  "field 'hooks.game_watchdog' must be an object");
            }
            for (const auto& entry : gw_val->object()) {
                if (entry.first != "locate") {
                    return make_error(ProfileError::unknown_field,
                                      "unknown field 'hooks.game_watchdog." + entry.first + "'");
                }
            }
            const auto* locate_val = find_member(*gw_val, "locate");
            if (!locate_val) {
                return make_error(ProfileError::missing_field,
                                  "'hooks.game_watchdog' needs locate");
            }
            GameWatchdogHook watchdog{};
            ProfileError kind = ProfileError::none;
            if (const std::string problem = parse_locator(*locate_val, "hooks.game_watchdog.locate",
                                                          watchdog.locate, kind);
                !problem.empty()) {
                return make_error(kind, problem);
            }
            if (!locator_has_step(watchdog.locate, "quit_flag")) {
                return make_error(ProfileError::missing_field,
                                  "'hooks.game_watchdog.locate' needs a step named 'quit_flag'");
            }
            profile.game_watchdog = std::move(watchdog);
        }

        if (const auto* ot_val = find_member(*hooks_val, "objective_text")) {
            if (ot_val->kind != JsonValue::Kind::object) {
                return make_error(ProfileError::invalid_field,
                                  "field 'hooks.objective_text' must be an object");
            }
            for (const auto& entry : ot_val->object()) {
                if (entry.first != "locate") {
                    return make_error(ProfileError::unknown_field,
                                      "unknown field 'hooks.objective_text." + entry.first + "'");
                }
            }
            const auto* locate_val = find_member(*ot_val, "locate");
            if (!locate_val) {
                return make_error(ProfileError::missing_field,
                                  "'hooks.objective_text' needs locate");
            }
            ObjectiveTextHook objective{};
            ProfileError kind = ProfileError::none;
            if (const std::string problem = parse_locator(*locate_val, "hooks.objective_text.locate",
                                                          objective.locate, kind);
                !problem.empty()) {
                return make_error(kind, problem);
            }
            for (const char* field :
                 {"native_lock", "lock", "unlock", "manager", "set_text", "print", "clear"}) {
                if (!locator_has_step(objective.locate, field)) {
                    return make_error(ProfileError::missing_field,
                                      std::string("'hooks.objective_text.locate' needs a step named '") +
                                          field + "'");
                }
            }
            profile.objective_text = std::move(objective);
        }

        if (const auto* tv_val = find_member(*hooks_val, "timecycle_vars")) {
            if (tv_val->kind != JsonValue::Kind::object) {
                return make_error(ProfileError::invalid_field,
                                  "field 'hooks.timecycle_vars' must be an object");
            }
            for (const auto& entry : tv_val->object()) {
                if (entry.first != "locate" && entry.first != "update_move_len") {
                    return make_error(ProfileError::unknown_field,
                                      "unknown field 'hooks.timecycle_vars." + entry.first + "'");
                }
            }
            const auto* locate_val = find_member(*tv_val, "locate");
            const auto* move_val = find_member(*tv_val, "update_move_len");
            if (!locate_val || !move_val) {
                return make_error(ProfileError::missing_field,
                                  "'hooks.timecycle_vars' needs locate and update_move_len");
            }
            TimecycleVarsHook timecycle{};
            if (move_val->kind != JsonValue::Kind::number ||
                !parse_positive_u32(move_val->str_val, timecycle.update_move_len) ||
                timecycle.update_move_len < 5u || timecycle.update_move_len > 16u) {
                return make_error(
                    ProfileError::invalid_field,
                    "field 'hooks.timecycle_vars.update_move_len' must be an integer between 5 and 16");
            }
            ProfileError kind = ProfileError::none;
            if (const std::string problem = parse_locator(*locate_val, "hooks.timecycle_vars.locate",
                                                          timecycle.locate, kind);
                !problem.empty()) {
                return make_error(kind, problem);
            }
            for (const char* field : {"update", "frame", "names", "name_count"}) {
                if (!locator_has_step(timecycle.locate, field)) {
                    return make_error(ProfileError::missing_field,
                                      std::string("'hooks.timecycle_vars.locate' needs a step named '") +
                                          field + "'");
                }
            }
            profile.timecycle_vars = std::move(timecycle);
        }

        if (const auto* nw_val = find_member(*hooks_val, "native_watch")) {
            if (nw_val->kind != JsonValue::Kind::array) {
                return make_error(ProfileError::invalid_field,
                                  "field 'hooks.native_watch' must be an array");
            }
            if (nw_val->array().size() > 64u) {
                return make_error(ProfileError::invalid_field,
                                  "field 'hooks.native_watch' may list at most 64 natives");
            }
            std::set<uint32_t> seen_rvas;
            for (std::size_t i = 0; i < nw_val->array().size(); ++i) {
                const auto& item = nw_val->array()[i];
                const std::string where = "hooks.native_watch[" + std::to_string(i) + "]";
                if (item.kind != JsonValue::Kind::object) {
                    return make_error(ProfileError::invalid_field,
                                      "field '" + where + "' must be an object");
                }
                for (const auto& entry : item.object()) {
                    if (entry.first != "name" && entry.first != "rva" &&
                        entry.first != "prologue" && entry.first != "move_len") {
                        return make_error(ProfileError::unknown_field,
                                          "unknown field '" + where + "." + entry.first + "'");
                    }
                }
                const auto* name_val = find_member(item, "name");
                const auto* rva_val = find_member(item, "rva");
                const auto* prologue_val = find_member(item, "prologue");
                const auto* move_val = find_member(item, "move_len");
                if (!name_val || !rva_val || !prologue_val || !move_val) {
                    return make_error(ProfileError::missing_field,
                                      "'" + where + "' needs name, rva, prologue and move_len");
                }

                NativeWatchHook watch{};
                if (name_val->kind != JsonValue::Kind::string || name_val->str_val.empty() ||
                    name_val->str_val.size() > 128u) {
                    return make_error(ProfileError::invalid_field,
                                      "field '" + where + ".name' must be a string of 1 to 128 bytes");
                }
                watch.name = name_val->str_val;
                if (!parse_nonzero_rva_u32(*rva_val, watch.rva)) {
                    return make_error(
                        ProfileError::invalid_field,
                        "field '" + where +
                            ".rva' must be a non-zero 32-bit unsigned integer or 0x hex string");
                }
                if (!seen_rvas.insert(watch.rva).second) {
                    return make_error(ProfileError::invalid_field,
                                      "field '" + where + ".rva' repeats an earlier entry");
                }
                if (move_val->kind != JsonValue::Kind::number ||
                    !parse_positive_u32(move_val->str_val, watch.move_len) ||
                    watch.move_len < 5u || watch.move_len > 16u) {
                    return make_error(ProfileError::invalid_field,
                                      "field '" + where + ".move_len' must be an integer between 5 and 16");
                }
                if (prologue_val->kind != JsonValue::Kind::string ||
                    !parse_hex_byte_sequence(prologue_val->str_val, watch.prologue) ||
                    watch.prologue.size() < std::max<std::size_t>(8u, watch.move_len) ||
                    watch.prologue.size() > 64u) {
                    return make_error(
                        ProfileError::invalid_field,
                        "field '" + where +
                            ".prologue' must be 8 to 64 space-separated hex bytes, at least move_len");
                }
                profile.native_watch.push_back(std::move(watch));
            }
        }
    }

    return ProfileParseResult{ProfileError::none, std::move(profile), {}};
}

ProfileParseResult load_profile_file(const std::filesystem::path& path)
{
    std::string contents;
    std::string io_error;
    if (!read_profile_file_bytes(path, contents, io_error))
        return make_error(ProfileError::io_error, std::move(io_error));

    return parse_profile_json(contents);
}

bool is_profile_schema_filename(const std::filesystem::path& path)
{
    const auto filename = path.filename().u8string();
    return equals_ignore_ascii_case_u8(filename, u8"schema.json") ||
           ends_with_ignore_ascii_case_u8(filename, u8".schema.json");
}

bool is_native_map_filename(const std::filesystem::path& path)
{
    const auto filename = path.filename().u8string();
    return starts_with_ignore_ascii_case_u8(filename, u8"natives");
}

bool is_json_schema_document(std::string_view json_text) noexcept
{
    try {
        JsonValue root;
        std::string parse_error;
        JsonParser parser(json_text);
        if (!parser.parse(root, parse_error) || root.kind != JsonValue::Kind::object)
            return false;

        const auto* dollar_schema = find_member(root, "$schema");
        if (!dollar_schema || dollar_schema->kind != JsonValue::Kind::string)
            return false;

        return find_member(root, "schema") == nullptr;
    } catch (...) {
        return false;
    }
}

ProfileDirectoryLoadResult load_profiles_from_directory(const std::filesystem::path& profiles_dir)
{
    ProfileDirectoryLoadResult result{};

    std::error_code ec;
    std::filesystem::directory_iterator it(profiles_dir, ec);
    if (ec)
        return result;

    result.directory_available = true;

    struct Candidate {
        std::u8string sort_key;
        std::filesystem::path path;
    };

    std::vector<Candidate> candidates;
    std::size_t scanned_entries = 0u;
    const std::filesystem::directory_iterator end;
    while (it != end) {
        if (++scanned_entries > max_profile_directory_entries)
            break;
        const auto& entry = *it;
        std::error_code entry_ec;
        const auto status = entry.symlink_status(entry_ec);
        if (!entry_ec && std::filesystem::is_regular_file(status)) {
            try {
                if (has_json_extension_u8(entry.path())) {
                    candidates.push_back(Candidate{
                        entry.path().filename().u8string(),
                        entry.path(),
                    });
                }
            } catch (...) {
                // Skip entries with non-UTF-8/unpaired-surrogate filenames safely.
            }
        }
        it.increment(ec);
        if (ec)
            break;
    }

    std::sort(candidates.begin(), candidates.end(),
              [](const Candidate& lhs, const Candidate& rhs) {
                  if (lhs.sort_key != rhs.sort_key)
                      return lhs.sort_key < rhs.sort_key;
                  return lhs.path.native() < rhs.path.native();
              });

    for (const auto& candidate : candidates) {
        if (is_profile_schema_filename(candidate.path)) {
            result.skipped_schema_paths.push_back(candidate.path);
            continue;
        }

        if (is_native_map_filename(candidate.path)) {
            result.native_map_paths.push_back(candidate.path);
            continue;
        }

        std::string contents;
        std::string io_error;
        if (!read_profile_file_bytes(candidate.path, contents, io_error)) {
            result.failures.push_back(ProfileLoadFailure{
                candidate.path,
                ProfileError::io_error,
                std::move(io_error),
            });
            continue;
        }

        if (is_json_schema_document(contents)) {
            result.skipped_schema_paths.push_back(candidate.path);
            continue;
        }

        auto parsed = parse_profile_json(contents);
        if (parsed.error == ProfileError::none) {
            result.profiles.push_back(LoadedProfileEntry{
                candidate.path,
                std::move(parsed.profile),
            });
        } else {
            result.failures.push_back(ProfileLoadFailure{
                candidate.path,
                parsed.error,
                std::move(parsed.message),
            });
        }
    }

    return result;
}

std::optional<PeIdentity> inspect_pe_header(std::span<const std::byte> image_bytes) noexcept
{
    constexpr std::size_t dos_header_size = 0x40u;
    constexpr std::size_t dos_lfanew_offset = 0x3Cu;
    constexpr std::size_t pe_signature_size = 4u;
    constexpr std::size_t coff_header_size = 20u;
    constexpr std::size_t coff_machine_offset = 0u;
    constexpr std::size_t coff_timestamp_offset = 4u;
    constexpr std::size_t coff_optional_header_size_offset = 16u;
    constexpr std::size_t optional_magic_offset = 0u;
    constexpr std::size_t optional_image_size_offset = 56u;
    constexpr std::size_t min_optional_header_size = 60u;
    constexpr uint16_t amd64_machine = 0x8664u;
    constexpr uint16_t pe32_magic = 0x010Bu;
    constexpr uint16_t pe32_plus_magic = 0x020Bu;

    if (image_bytes.size() < dos_header_size)
        return std::nullopt;

    if (std::to_integer<uint8_t>(image_bytes[0]) != 'M' ||
        std::to_integer<uint8_t>(image_bytes[1]) != 'Z') {
        return std::nullopt;
    }

    const uint32_t pe_offset = read_le32(image_bytes, dos_lfanew_offset);
    if (pe_offset < dos_header_size || pe_offset > image_bytes.size())
        return std::nullopt;

    const std::size_t pe_pos = static_cast<std::size_t>(pe_offset);
    if (image_bytes.size() - pe_pos < pe_signature_size + coff_header_size)
        return std::nullopt;

    if (std::to_integer<uint8_t>(image_bytes[pe_pos]) != 'P' ||
        std::to_integer<uint8_t>(image_bytes[pe_pos + 1u]) != 'E' ||
        std::to_integer<uint8_t>(image_bytes[pe_pos + 2u]) != 0u ||
        std::to_integer<uint8_t>(image_bytes[pe_pos + 3u]) != 0u) {
        return std::nullopt;
    }

    const std::size_t coff_offset = pe_pos + pe_signature_size;
    const uint16_t machine = read_le16(image_bytes, coff_offset + coff_machine_offset);
    const uint32_t coff_timestamp = read_le32(image_bytes, coff_offset + coff_timestamp_offset);
    const uint16_t optional_header_size =
        read_le16(image_bytes, coff_offset + coff_optional_header_size_offset);

    if (optional_header_size < min_optional_header_size)
        return std::nullopt;

    const std::size_t optional_offset = coff_offset + coff_header_size;
    if (image_bytes.size() - optional_offset < optional_header_size)
        return std::nullopt;

    const uint16_t optional_magic =
        read_le16(image_bytes, optional_offset + optional_magic_offset);
    if (optional_magic != pe32_plus_magic && optional_magic != pe32_magic)
        return std::nullopt;
    if (machine == amd64_machine && optional_magic != pe32_plus_magic)
        return std::nullopt;

    const uint32_t image_size =
        read_le32(image_bytes, optional_offset + optional_image_size_offset);
    if (image_size == 0u)
        return std::nullopt;

    PeIdentity identity{};
    identity.machine = machine;
    identity.image_size = image_size;
    identity.coff_timestamp = coff_timestamp;
    return identity;
}

ProfileMatchResult match_profile(const Profile& profile, const PeIdentity& identity)
{
    ProfileMatchResult result{};
    result.integration_verified = profile.integration_verified;

    if (identity.image_size != profile.pe_image_size) {
        result.status = ProfileMatchStatus::image_size_mismatch;
        result.message = "PE SizeOfImage mismatch for profile '" + profile.build +
                         "': expected " + std::to_string(profile.pe_image_size) + ", got " +
                         std::to_string(identity.image_size);
        return result;
    }

    if (identity.coff_timestamp != profile.coff_timestamp) {
        result.status = ProfileMatchStatus::timestamp_mismatch;
        result.message = "PE COFF TimeDateStamp mismatch for profile '" + profile.build +
                         "': expected " + format_hex_u32(profile.coff_timestamp) + ", got " +
                         format_hex_u32(identity.coff_timestamp);
        return result;
    }

    if (!identity.sha256.empty() && !equals_ignore_ascii_case(identity.sha256, profile.sha256)) {
        result.status = ProfileMatchStatus::sha256_mismatch;
        result.message = "SHA-256 mismatch for profile '" + profile.build + "': expected " +
                         profile.sha256 + ", got " + identity.sha256;
        return result;
    }

    result.status = ProfileMatchStatus::matched;
    result.message = "profile '" + profile.build + "' matched executable identity";
    return result;
}

} // namespace vise::core
