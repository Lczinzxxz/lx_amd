#include <vise/native_registry.hpp>
#include <vise/sprite_budget.hpp>

#include <algorithm>
#include <array>
#include <cstddef>
#include <cstdint>
#include <limits>
#include <memory>
#include <set>
#include <string>
#include <string_view>
#include <unordered_set>
#include <utility>
#include <vector>

namespace vise::core {
namespace {

constexpr std::size_t max_native_map_json_bytes = 16u * 1024u * 1024u;
constexpr std::size_t max_json_depth = 32u;
constexpr std::size_t max_json_values = 262144u;
constexpr std::string_view expected_native_map_schema = "vise.native_map.v1";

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
        if (input_.size() > max_native_map_json_bytes) {
            error_message = "native map JSON exceeds maximum supported size";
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
                if (unit == 0u) {
                    error_message = "embedded NUL character in JSON string";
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

NativeMapParseResult make_map_error(NativeMapError error, std::string message)
{
    NativeMapParseResult result{};
    result.error = error;
    result.message = std::move(message);
    return result;
}

bool parse_decimal_u64(std::string_view raw, uint64_t& out) noexcept
{
    if (raw.empty())
        return false;
    uint64_t value = 0;
    for (char ch : raw) {
        if (!is_ascii_digit(ch))
            return false;
        const uint64_t digit = static_cast<uint64_t>(ch - '0');
        if (value > (std::numeric_limits<uint64_t>::max() - digit) / 10u)
            return false;
        value = value * 10u + digit;
    }
    out = value;
    return true;
}

bool parse_hex_u64(std::string_view raw, uint64_t& out) noexcept
{
    if (raw.size() < 3u || raw[0] != '0' || raw[1] != 'x')
        return false;
    const std::size_t hex_len = raw.size() - 2u;
    if (hex_len > 16u)
        return false;
    uint64_t value = 0;
    for (std::size_t i = 2u; i < raw.size(); ++i) {
        const int digit = hex_digit_value(raw[i]);
        if (digit < 0)
            return false;
        value = (value << 4u) | static_cast<uint64_t>(digit);
    }
    out = value;
    return true;
}

bool parse_u64_json(const JsonValue& val, uint64_t& out) noexcept
{
    if (val.kind == JsonValue::Kind::number)
        return parse_decimal_u64(val.str_val, out);
    if (val.kind == JsonValue::Kind::string)
        return parse_hex_u64(val.str_val, out);
    return false;
}

bool parse_u32_json(const JsonValue& val, uint32_t& out) noexcept
{
    uint64_t wide = 0;
    if (val.kind == JsonValue::Kind::number) {
        if (!parse_decimal_u64(val.str_val, wide))
            return false;
    } else if (val.kind == JsonValue::Kind::string) {
        if (val.str_val.size() < 3u || val.str_val.size() > 10u)
            return false;
        if (!parse_hex_u64(val.str_val, wide))
            return false;
    } else {
        return false;
    }

    if (wide > std::numeric_limits<uint32_t>::max())
        return false;
    out = static_cast<uint32_t>(wide);
    return true;
}

} // namespace

uint32_t joaat(std::string_view text) noexcept
{
    uint32_t hash = 0;
    for (char ch : text) {
        unsigned char byte = static_cast<unsigned char>(ch);
        if (byte >= 'A' && byte <= 'Z')
            byte = static_cast<unsigned char>(byte - 'A' + 'a');
        hash += static_cast<uint32_t>(byte);
        hash += (hash << 10u);
        hash ^= (hash >> 6u);
    }
    hash += (hash << 3u);
    hash ^= (hash >> 11u);
    hash += (hash << 15u);
    return hash;
}

vise_status_t NativeRegistry::register_native(uint64_t hash, NativeHandler handler, void* user,
                                              std::string_view name)
{
    if (hash == 0 || handler == nullptr)
        return VISE_ERR_INVALID_ARG;
    if (hash_index_.find(hash) != hash_index_.end())
        return VISE_ERR_ALREADY_REGISTERED;

    NativeDescriptor desc{};
    desc.hash = hash;
    desc.name.assign(name);
    desc.handler = handler;
    desc.user = user;

    std::size_t slot_index = 0;
    bool reused_slot = false;
    bool appended_slot = false;
    if (!free_slots_.empty()) {
        slot_index = free_slots_.back();
        reused_slot = true;
    } else {
        free_slots_.reserve(descriptors_.size() + 1u);
        slot_index = descriptors_.size();
        descriptors_.emplace_back();
        appended_slot = true;
    }

    bool inserted_hash = false;
    try {
        hash_index_.emplace(hash, slot_index);
        inserted_hash = true;
        if (!desc.name.empty() && name_index_.find(desc.name) == name_index_.end())
            name_index_.emplace(desc.name, hash);
        if (!desc.name.empty())
            index_joaat_name(desc.name, hash);
    } catch (...) {
        if (inserted_hash)
            hash_index_.erase(hash);
        if (appended_slot)
            descriptors_.pop_back();
        throw;
    }

    if (reused_slot)
        free_slots_.pop_back();
    descriptors_[slot_index] = std::move(desc);
    ++active_count_;
    return VISE_OK;
}

vise_status_t NativeRegistry::register_interface_method(InterfaceMethodKey key,
                                                        NativeHandler handler, void* user,
                                                        uint64_t alias_hash, std::string_view name)
{
    if (key.type_id == 0 || handler == nullptr)
        return VISE_ERR_INVALID_ARG;
    if (interface_index_.find(key) != interface_index_.end())
        return VISE_ERR_ALREADY_REGISTERED;
    if (alias_hash != 0 && hash_index_.find(alias_hash) != hash_index_.end())
        return VISE_ERR_ALREADY_REGISTERED;

    NativeDescriptor desc{};
    desc.hash = alias_hash;
    desc.interface_method = key;
    desc.name.assign(name);
    desc.handler = handler;
    desc.user = user;

    std::size_t slot_index = 0;
    bool reused_slot = false;
    bool appended_slot = false;
    if (!free_slots_.empty()) {
        slot_index = free_slots_.back();
        reused_slot = true;
    } else {
        free_slots_.reserve(descriptors_.size() + 1u);
        slot_index = descriptors_.size();
        descriptors_.emplace_back();
        appended_slot = true;
    }

    bool inserted_interface = false;
    bool inserted_hash = false;
    try {
        interface_index_.emplace(key, slot_index);
        inserted_interface = true;
        if (alias_hash != 0) {
            hash_index_.emplace(alias_hash, slot_index);
            inserted_hash = true;
            if (!desc.name.empty() && name_index_.find(desc.name) == name_index_.end())
                name_index_.emplace(desc.name, alias_hash);
            if (!desc.name.empty())
                index_joaat_name(desc.name, alias_hash);
        }
    } catch (...) {
        if (inserted_hash)
            hash_index_.erase(alias_hash);
        if (inserted_interface)
            interface_index_.erase(key);
        if (appended_slot)
            descriptors_.pop_back();
        throw;
    }

    if (reused_slot)
        free_slots_.pop_back();
    descriptors_[slot_index] = std::move(desc);
    ++active_count_;
    return VISE_OK;
}

void NativeRegistry::remove_entry(std::size_t slot_index)
{
    auto& slot = descriptors_[slot_index];
    if (!slot.has_value())
        return;

    const uint64_t removed_hash = slot->hash;
    const std::string removed_name = std::move(slot->name);
    const std::optional<InterfaceMethodKey> removed_interface = slot->interface_method;

    if (removed_hash != 0)
        hash_index_.erase(removed_hash);
    if (removed_interface.has_value())
        interface_index_.erase(*removed_interface);

    slot.reset();
    --active_count_;
    free_slots_.push_back(slot_index);

    if (removed_hash != 0 && !removed_name.empty()) {
        const auto name_it = name_index_.find(removed_name);
        if (name_it != name_index_.end() && name_it->second == removed_hash) {
            name_index_.erase(name_it);
            for (const auto& candidate : descriptors_) {
                if (candidate.has_value() && candidate->hash != 0 &&
                    candidate->name == removed_name) {
                    name_index_.emplace(candidate->name, candidate->hash);
                    break;
                }
            }
        }
        unindex_joaat_name(removed_name, removed_hash);
    }
}

void NativeRegistry::index_joaat_name(std::string_view name, uint64_t hash)
{
    if (name.empty() || hash == 0)
        return;
    const uint32_t full_hash = joaat(name);
    if (joaat_name_index_.find(full_hash) == joaat_name_index_.end())
        joaat_name_index_.emplace(full_hash, hash);
    const std::size_t sep = name.rfind("::");
    if (sep != std::string_view::npos && sep + 2u < name.size()) {
        const std::string_view bare = name.substr(sep + 2u);
        const uint32_t bare_hash = joaat(bare);
        if (joaat_name_index_.find(bare_hash) == joaat_name_index_.end())
            joaat_name_index_.emplace(bare_hash, hash);
    }
}

void NativeRegistry::unindex_joaat_name(std::string_view name, uint64_t hash)
{
    if (name.empty() || hash == 0)
        return;
    const auto erase_and_refill = [&](uint32_t key) {
        const auto it = joaat_name_index_.find(key);
        if (it == joaat_name_index_.end() || it->second != hash)
            return;
        joaat_name_index_.erase(it);
        for (const auto& candidate : descriptors_) {
            if (!candidate.has_value() || candidate->hash == 0 || candidate->name.empty())
                continue;
            const std::string_view cname = candidate->name;
            if (joaat(cname) == key) {
                joaat_name_index_.emplace(key, candidate->hash);
                return;
            }
            const std::size_t sep = cname.rfind("::");
            if (sep != std::string_view::npos && sep + 2u < cname.size() &&
                joaat(cname.substr(sep + 2u)) == key) {
                joaat_name_index_.emplace(key, candidate->hash);
                return;
            }
        }
    };
    erase_and_refill(joaat(name));
    const std::size_t sep = name.rfind("::");
    if (sep != std::string_view::npos && sep + 2u < name.size())
        erase_and_refill(joaat(name.substr(sep + 2u)));
}

vise_status_t NativeRegistry::unregister_native(uint64_t hash)
{
    if (hash == 0)
        return VISE_ERR_NOT_FOUND;
    const auto it = hash_index_.find(hash);
    if (it == hash_index_.end())
        return VISE_ERR_NOT_FOUND;

    remove_entry(it->second);
    return VISE_OK;
}

vise_status_t NativeRegistry::unregister_interface_method(InterfaceMethodKey key)
{
    if (key.type_id == 0)
        return VISE_ERR_NOT_FOUND;
    const auto it = interface_index_.find(key);
    if (it == interface_index_.end())
        return VISE_ERR_NOT_FOUND;

    remove_entry(it->second);
    return VISE_OK;
}

bool NativeRegistry::contains(uint64_t hash) const noexcept
{
    if (hash == 0)
        return false;
    if (hash_index_.find(hash) != hash_index_.end())
        return true;
    return host_fallback_.exists && host_fallback_.exists(host_fallback_.user, hash);
}

bool NativeRegistry::contains_interface(InterfaceMethodKey key) const noexcept
{
    return key.type_id != 0 && interface_index_.find(key) != interface_index_.end();
}

std::size_t NativeRegistry::count() const noexcept
{
    return active_count_;
}

vise_status_t NativeRegistry::invoke(uint64_t hash, NativeCallContext& ctx) const noexcept
{
    if (hash == 0)
        return VISE_ERR_NOT_FOUND;
    decltype(NativeDescriptor::handler) handler = nullptr;
    void* user = nullptr;
    {
        const auto it = hash_index_.find(hash);
        if (it == hash_index_.end()) {
            if (host_fallback_.invoke) {
                const auto status = host_fallback_.invoke(host_fallback_.user, hash, ctx);
                if (status == VISE_OK)
                    sprite_budget_note(hash);
                return status;
            }
            return VISE_ERR_NOT_FOUND;
        }

        const auto& slot = descriptors_[it->second];
        if (!slot.has_value() || slot->handler == nullptr)
            return VISE_ERR_NOT_FOUND;
        handler = slot->handler;
        user = slot->user;
    }

    sprite_budget_note(hash);
    return handler(user, ctx);
}

vise_status_t NativeRegistry::invoke_interface(InterfaceMethodKey key,
                                               NativeCallContext& ctx) const noexcept
{
    if (key.type_id == 0)
        return VISE_ERR_NOT_FOUND;
    decltype(NativeDescriptor::handler) handler = nullptr;
    void* user = nullptr;
    {
        const auto it = interface_index_.find(key);
        if (it == interface_index_.end())
            return VISE_ERR_NOT_FOUND;

        const auto& slot = descriptors_[it->second];
        if (!slot.has_value() || slot->handler == nullptr)
            return VISE_ERR_NOT_FOUND;
        handler = slot->handler;
        user = slot->user;
    }

    return handler(user, ctx);
}

std::optional<uint64_t> NativeRegistry::find_hash_by_name(std::string_view name) const noexcept
{
    if (name.empty())
        return std::nullopt;
    const auto it = name_index_.find(name);
    if (it != name_index_.end())
        return it->second;
    if (host_fallback_.resolve) {
        const uint64_t h = host_fallback_.resolve(host_fallback_.user, name);
        if (h != 0)
            return h;
    }
    return std::nullopt;
}

std::optional<uint64_t> NativeRegistry::find_hash_by_joaat(uint32_t name_joaat) const noexcept
{
    const auto it = joaat_name_index_.find(name_joaat);
    if (it == joaat_name_index_.end())
        return std::nullopt;
    return it->second;
}

const NativeDescriptor* NativeRegistry::find(uint64_t hash) const noexcept
{
    if (hash == 0)
        return nullptr;
    const auto it = hash_index_.find(hash);
    if (it == hash_index_.end())
        return nullptr;
    const auto& slot = descriptors_[it->second];
    return slot.has_value() ? &(*slot) : nullptr;
}

const NativeDescriptor* NativeRegistry::find_interface(InterfaceMethodKey key) const noexcept
{
    if (key.type_id == 0)
        return nullptr;
    const auto it = interface_index_.find(key);
    if (it == interface_index_.end())
        return nullptr;
    const auto& slot = descriptors_[it->second];
    return slot.has_value() ? &(*slot) : nullptr;
}

void NativeRegistry::clear() noexcept
{
    descriptors_.clear();
    free_slots_.clear();
    hash_index_.clear();
    interface_index_.clear();
    name_index_.clear();
    joaat_name_index_.clear();
    active_count_ = 0;
}

NativeMapParseResult parse_native_map_json(std::string_view json)
{
    JsonValue root;
    std::string parse_error;
    JsonParser parser(json);
    if (!parser.parse(root, parse_error))
        return make_map_error(NativeMapError::json_syntax, std::move(parse_error));

    if (root.kind != JsonValue::Kind::object) {
        return make_map_error(NativeMapError::invalid_schema,
                              "native map root JSON value must be an object");
    }

    if (const auto* schema_val = find_member(root, "schema")) {
        if (schema_val->kind != JsonValue::Kind::string ||
            schema_val->str_val != expected_native_map_schema) {
            return make_map_error(NativeMapError::invalid_schema,
                                  "native map schema must be 'vise.native_map.v1'");
        }
    }

    static constexpr std::array<std::string_view, 5> allowed_top_level = {
        "schema",
        "build",
        "source",
        "notes",
        "natives",
    };

    for (const auto& entry : root.object()) {
        if (std::find(allowed_top_level.begin(), allowed_top_level.end(), entry.first) ==
            allowed_top_level.end()) {
            return make_map_error(NativeMapError::unknown_field,
                                  "unknown native map field '" + entry.first + "'");
        }
    }

    const auto* schema_val = find_member(root, "schema");
    if (!schema_val)
        return make_map_error(NativeMapError::missing_field, "missing required field 'schema'");

    const auto* natives_val = find_member(root, "natives");
    if (!natives_val)
        return make_map_error(NativeMapError::missing_field, "missing required field 'natives'");
    if (natives_val->kind != JsonValue::Kind::array)
        return make_map_error(NativeMapError::invalid_field, "field 'natives' must be an array");

    NativeMapParseResult result{};
    result.schema = schema_val->str_val;

    if (const auto* build_val = find_member(root, "build")) {
        if (build_val->kind != JsonValue::Kind::string || build_val->str_val.empty()) {
            return make_map_error(NativeMapError::invalid_field,
                                  "field 'build' must be a non-empty string");
        }
        result.build = build_val->str_val;
    }

    if (const auto* source_val = find_member(root, "source")) {
        if (source_val->kind != JsonValue::Kind::string) {
            return make_map_error(NativeMapError::invalid_field,
                                  "field 'source' must be a string");
        }
        result.source = source_val->str_val;
    }

    if (const auto* notes_val = find_member(root, "notes")) {
        if (notes_val->kind != JsonValue::Kind::string) {
            return make_map_error(NativeMapError::invalid_field,
                                  "field 'notes' must be a string");
        }
        result.notes = notes_val->str_val;
    }

    static constexpr std::array<std::string_view, 6> allowed_entry_fields = {
        "hash",
        "name",
        "rva",
        "interface_type_id",
        "method_slot",
        "verified_x64_sig",
    };

    std::unordered_set<uint64_t> seen_hashes;
    std::set<InterfaceMethodKey> seen_interfaces;
    result.entries.reserve(natives_val->array().size());

    for (std::size_t idx = 0; idx < natives_val->array().size(); ++idx) {
        const auto& item = natives_val->array()[idx];
        if (item.kind != JsonValue::Kind::object) {
            return make_map_error(NativeMapError::invalid_field,
                                  "native map entry must be an object");
        }

        for (const auto& member : item.object()) {
            if (std::find(allowed_entry_fields.begin(), allowed_entry_fields.end(), member.first) ==
                allowed_entry_fields.end()) {
                return make_map_error(NativeMapError::unknown_field,
                                      "unknown native entry field '" + member.first + "'");
            }
        }

        // Tooling metadata only. The runtime still marshals each caller's signature.
        if (const auto* sig = find_member(item, "verified_x64_sig")) {
            if (sig->kind != JsonValue::Kind::string || sig->str_val.size() > 256u ||
                sig->str_val.find("->") == std::string::npos)
                return make_map_error(NativeMapError::invalid_field,
                                      "entry 'verified_x64_sig' must be an ABI signature");
        }

        NativeMapEntry entry{};

        if (const auto* hash_val = find_member(item, "hash")) {
            uint64_t parsed_hash = 0;
            if (!parse_u64_json(*hash_val, parsed_hash) || parsed_hash == 0) {
                return make_map_error(NativeMapError::invalid_field,
                                      "entry 'hash' must be a non-zero 64-bit integer or 0x hex string");
            }
            entry.hash = parsed_hash;
        }

        if (const auto* name_val = find_member(item, "name")) {
            if (name_val->kind != JsonValue::Kind::string || name_val->str_val.empty()) {
                return make_map_error(NativeMapError::invalid_field,
                                      "entry 'name' must be a non-empty string");
            }
            entry.name = name_val->str_val;
        }

        if (const auto* rva_val = find_member(item, "rva")) {
            uint32_t parsed_rva = 0;
            if (!parse_u32_json(*rva_val, parsed_rva) || parsed_rva == 0) {
                return make_map_error(
                    NativeMapError::invalid_field,
                    "entry 'rva' must be a non-zero 32-bit unsigned integer or 0x hex string");
            }
            entry.rva = parsed_rva;
        }

        const auto* type_id_val = find_member(item, "interface_type_id");
        const auto* slot_val = find_member(item, "method_slot");
        if ((type_id_val != nullptr) != (slot_val != nullptr)) {
            return make_map_error(
                NativeMapError::invalid_field,
                "entry 'interface_type_id' and 'method_slot' must be specified together");
        }

        if (type_id_val != nullptr && slot_val != nullptr) {
            uint32_t parsed_type_id = 0;
            if (!parse_u32_json(*type_id_val, parsed_type_id) || parsed_type_id == 0) {
                return make_map_error(
                    NativeMapError::invalid_field,
                    "entry 'interface_type_id' must be a non-zero 32-bit integer or 0x hex string");
            }

            uint32_t parsed_slot = 0;
            if (!parse_u32_json(*slot_val, parsed_slot)) {
                return make_map_error(
                    NativeMapError::invalid_field,
                    "entry 'method_slot' must be a 32-bit unsigned integer or 0x hex string");
            }

            entry.interface_type_id = parsed_type_id;
            entry.method_slot = parsed_slot;
        }

        if (entry.hash == 0 && !entry.interface_key().has_value()) {
            return make_map_error(
                NativeMapError::missing_field,
                "native entry must specify 'hash' or an ('interface_type_id', 'method_slot') pair");
        }

        if (entry.hash != 0 && !seen_hashes.insert(entry.hash).second) {
            return make_map_error(NativeMapError::duplicate_entry,
                                  "duplicate native 'hash' in native map");
        }

        if (const auto key = entry.interface_key();
            key.has_value() && !seen_interfaces.insert(*key).second) {
            return make_map_error(NativeMapError::duplicate_entry,
                                  "duplicate ('interface_type_id', 'method_slot') in native map");
        }

        result.entries.push_back(std::move(entry));
    }

    return result;
}

} // namespace vise::core
