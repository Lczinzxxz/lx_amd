#include <vise/modshop_tables.hpp>

#include <vise/fault_guard.hpp>
#include <vise/mod_package.hpp>
#include <vise/native_registry.hpp>
#include <vise/text_labels.hpp>

#include <algorithm>
#include <cerrno>
#include <charconv>
#include <cmath>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <fstream>
#include <limits>
#include <set>
#include <system_error>

#ifdef _WIN32
#  ifndef WIN32_LEAN_AND_MEAN
#    define WIN32_LEAN_AND_MEAN
#  endif
#  ifndef NOMINMAX
#    define NOMINMAX
#  endif
#  include <windows.h>
#elif defined(PENGVIN_NATIVE)
#  include <sys/mman.h>
#endif

#if defined(PENGVIN_NATIVE)
extern "C" {
bool pengvin_vise_title_code(const void* site, uint8_t* out, size_t len) noexcept;
bool pengvin_vise_install_detour(void* site, const uint8_t* expected, size_t expected_len, void* detour,
                                 void** out_trampoline) noexcept;
bool pengvin_vise_remove_detour(void* site) noexcept;
const char* pengvin_vise_last_detour_refusal() noexcept;
}
#endif

namespace vise::core {

namespace {

inline uint16_t load_u16(const uint8_t* p) noexcept
{
    uint16_t v = 0u;
    std::memcpy(&v, p, sizeof(v));
    return v;
}

inline uint32_t load_u32(const uint8_t* p) noexcept
{
    uint32_t v = 0u;
    std::memcpy(&v, p, sizeof(v));
    return v;
}

inline uint64_t load_u64(const uint8_t* p) noexcept
{
    uint64_t v = 0u;
    std::memcpy(&v, p, sizeof(v));
    return v;
}

inline void* load_ptr(const uint8_t* p) noexcept
{
    void* v = nullptr;
    std::memcpy(&v, p, sizeof(v));
    return v;
}

inline void store_u16(uint8_t* p, uint16_t v) noexcept
{
    std::memcpy(p, &v, sizeof(v));
}

inline void store_u32(uint8_t* p, uint32_t v) noexcept
{
    std::memcpy(p, &v, sizeof(v));
}

inline void store_u64(uint8_t* p, uint64_t v) noexcept
{
    std::memcpy(p, &v, sizeof(v));
}

inline void store_f32(uint8_t* p, float v) noexcept
{
    std::memcpy(p, &v, sizeof(v));
}

inline void store_ptr(uint8_t* p, void* v) noexcept
{
    std::memcpy(p, &v, sizeof(v));
}

inline std::size_t align64(std::size_t n) noexcept
{
    return (n + 63u) & ~static_cast<std::size_t>(63u);
}

inline void copy_cstr_truncated(char* dst, std::size_t cap, std::string_view src) noexcept
{
    if (dst == nullptr || cap == 0u)
        return;
    const std::size_t n = std::min(cap - 1u, src.size());
    if (n > 0u)
        std::memcpy(dst, src.data(), n);
    dst[n] = '\0';
}

inline bool is_ascii_digit(char ch) noexcept
{
    return ch >= '0' && ch <= '9';
}

inline char ascii_lower_char(char ch) noexcept
{
    return (ch >= 'A' && ch <= 'Z') ? static_cast<char>(ch + 32) : ch;
}

inline bool iequals_ascii(std::string_view a, std::string_view b) noexcept
{
    if (a.size() != b.size())
        return false;
    for (std::size_t i = 0u; i < a.size(); ++i) {
        if (ascii_lower_char(a[i]) != ascii_lower_char(b[i]))
            return false;
    }
    return true;
}

inline bool ends_with_ci(std::string_view text, std::string_view suffix) noexcept
{
    return text.size() >= suffix.size() &&
           iequals_ascii(text.substr(text.size() - suffix.size()), suffix);
}

inline int hex_nibble(char ch) noexcept
{
    if (ch >= '0' && ch <= '9')
        return ch - '0';
    if (ch >= 'a' && ch <= 'f')
        return ch - 'a' + 10;
    if (ch >= 'A' && ch <= 'F')
        return ch - 'A' + 10;
    return -1;
}

inline bool valid_utf8_strict(std::string_view text) noexcept
{
    std::size_t i = 0u;
    while (i < text.size()) {
        const auto lead = static_cast<unsigned char>(text[i]);
        if (lead < 0x80u) {
            ++i;
            continue;
        }
        std::size_t cont = 0u;
        uint32_t cp = 0u;
        uint32_t min_cp = 0u;
        if ((lead & 0xE0u) == 0xC0u) {
            cont = 1u;
            cp = lead & 0x1Fu;
            min_cp = 0x80u;
        } else if ((lead & 0xF0u) == 0xE0u) {
            cont = 2u;
            cp = lead & 0x0Fu;
            min_cp = 0x800u;
        } else if ((lead & 0xF8u) == 0xF0u) {
            cont = 3u;
            cp = lead & 0x07u;
            min_cp = 0x10000u;
        } else {
            return false;
        }
        if (i + cont >= text.size())
            return false;
        for (std::size_t k = 1u; k <= cont; ++k) {
            const auto next = static_cast<unsigned char>(text[i + k]);
            if ((next & 0xC0u) != 0x80u)
                return false;
            cp = (cp << 6u) | (next & 0x3Fu);
        }
        if (cp < min_cp || cp > 0x10FFFFu || (cp >= 0xD800u && cp <= 0xDFFFu))
            return false;
        i += cont + 1u;
    }
    return true;
}

inline void append_utf8_cp(std::string& out, uint32_t cp)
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

bool parse_hex_u32(std::string_view s, uint32_t& out) noexcept
{
    if (s.size() < 3u || s[0] != '0' || (s[1] != 'x' && s[1] != 'X'))
        return false;
    const std::string_view digits = s.substr(2u);
    if (digits.empty() || digits.size() > 8u)
        return false;
    uint32_t val = 0u;
    for (const char ch : digits) {
        const int nib = hex_nibble(ch);
        if (nib < 0)
            return false;
        val = (val << 4u) | static_cast<uint32_t>(nib);
    }
    out = val;
    return true;
}

bool parse_hex_u64(std::string_view s, uint64_t& out) noexcept
{
    if (s.size() < 3u || s[0] != '0' || (s[1] != 'x' && s[1] != 'X'))
        return false;
    const std::string_view digits = s.substr(2u);
    if (digits.empty() || digits.size() > 16u)
        return false;
    uint64_t val = 0u;
    for (const char ch : digits) {
        const int nib = hex_nibble(ch);
        if (nib < 0)
            return false;
        val = (val << 4u) | static_cast<uint64_t>(nib);
    }
    out = val;
    return true;
}

uint32_t resolve_hash_string(std::string_view text) noexcept
{
    uint32_t hex_val = 0u;
    if (parse_hex_u32(text, hex_val))
        return hex_val;
    if (iequals_ascii(text, "car") || iequals_ascii(text, "car_shop") ||
        iequals_ascii(text, "mod_shop")) {
        return kModShopCarShop;
    }
    if (iequals_ascii(text, "bodywork"))
        return kModShopBodyworkPage;
    if (iequals_ascii(text, "glass_item"))
        return kModShopGlassItem;
    if (iequals_ascii(text, "bull_part"))
        return kModShopBullPart;
    if (iequals_ascii(text, "bull_slot"))
        return kModShopBullSlot;
    if (iequals_ascii(text, "bull_list"))
        return kModShopBullList;
    if (iequals_ascii(text, "glass_list"))
        return kModShopGlassList;
    if (iequals_ascii(text, "rear_list"))
        return kModShopRearList;
    return modshop_joaat(text);
}

// Flat-pool JSON DOM (no recursive std::vector<T> by value, portable across
// MSVC, GCC libstdc++, and Clang libc++).
struct JsonNode {
    enum class Kind : uint8_t {
        null_val,
        bool_val,
        number_val,
        string_val,
        array_val,
        object_val,
    };

    Kind kind = Kind::null_val;
    bool bool_data = false;
    std::string text;
    std::vector<uint32_t> children;
    std::vector<std::string> keys; // parallel to children for object_val
};

struct JsonDoc {
    std::vector<JsonNode> nodes;
    uint32_t root = 0u;

    const JsonNode& at(uint32_t idx) const noexcept { return nodes[idx]; }

    const JsonNode* find_member(uint32_t obj_idx, std::string_view name,
                                uint32_t* out_idx = nullptr) const noexcept
    {
        const auto& obj = nodes[obj_idx];
        if (obj.kind != JsonNode::Kind::object_val)
            return nullptr;
        for (std::size_t i = 0u; i < obj.keys.size(); ++i) {
            if (obj.keys[i] == name) {
                if (out_idx != nullptr)
                    *out_idx = obj.children[i];
                return &nodes[obj.children[i]];
            }
        }
        return nullptr;
    }
};

class StrictJsonParser {
public:
    StrictJsonParser(std::string_view input, JsonDoc& doc) noexcept
        : input_(input), doc_(doc)
    {
    }

    bool parse(std::string& error)
    {
        if (input_.empty()) {
            error = "empty JSON input";
            return false;
        }
        if (input_.size() > kModShopMaxJsonBytes) {
            error = "JSON exceeds 64 KiB cap";
            return false;
        }
        if (input_.size() >= 3u &&
            static_cast<unsigned char>(input_[0]) == 0xEFu &&
            static_cast<unsigned char>(input_[1]) == 0xBBu &&
            static_cast<unsigned char>(input_[2]) == 0xBFu) {
            error = "UTF-8 BOM is not allowed";
            return false;
        }
        if (!valid_utf8_strict(input_)) {
            error = "invalid UTF-8 encoding";
            return false;
        }

        skip_ws();
        uint32_t root_idx = 0u;
        if (!parse_value(root_idx, 0u)) {
            error = error_;
            return false;
        }
        skip_ws();
        if (pos_ != input_.size()) {
            error = "unexpected trailing characters";
            return false;
        }
        doc_.root = root_idx;
        return true;
    }

private:
    bool fail(std::string msg)
    {
        if (error_.empty())
            error_ = "offset " + std::to_string(pos_) + ": " + std::move(msg);
        return false;
    }

    void skip_ws() noexcept
    {
        while (pos_ < input_.size()) {
            const char c = input_[pos_];
            if (c != ' ' && c != '\t' && c != '\n' && c != '\r')
                break;
            ++pos_;
        }
    }

    bool alloc_node(uint32_t& out_idx)
    {
        if (doc_.nodes.size() >= 4096u)
            return fail("too many JSON values");
        out_idx = static_cast<uint32_t>(doc_.nodes.size());
        doc_.nodes.emplace_back();
        return true;
    }

    bool parse_value(uint32_t& out_idx, std::size_t depth)
    {
        if (depth > kModShopMaxJsonDepth)
            return fail("nesting exceeds depth limit (8)");
        if (pos_ >= input_.size())
            return fail("unexpected end of input");

        const char c = input_[pos_];
        if (c == '{')
            return parse_object(out_idx, depth);
        if (c == '[')
            return parse_array(out_idx, depth);
        if (c == '"') {
            if (!alloc_node(out_idx))
                return false;
            doc_.nodes[out_idx].kind = JsonNode::Kind::string_val;
            return parse_string(doc_.nodes[out_idx].text, false);
        }
        if (c == 't') {
            if (!consume_literal("true") || !alloc_node(out_idx))
                return false;
            doc_.nodes[out_idx].kind = JsonNode::Kind::bool_val;
            doc_.nodes[out_idx].bool_data = true;
            return true;
        }
        if (c == 'f') {
            if (!consume_literal("false") || !alloc_node(out_idx))
                return false;
            doc_.nodes[out_idx].kind = JsonNode::Kind::bool_val;
            doc_.nodes[out_idx].bool_data = false;
            return true;
        }
        if (c == 'n') {
            if (!consume_literal("null") || !alloc_node(out_idx))
                return false;
            doc_.nodes[out_idx].kind = JsonNode::Kind::null_val;
            return true;
        }
        if (c == '-' || is_ascii_digit(c)) {
            if (!alloc_node(out_idx))
                return false;
            doc_.nodes[out_idx].kind = JsonNode::Kind::number_val;
            return parse_number(doc_.nodes[out_idx].text);
        }
        return fail("unexpected token");
    }

    bool consume_literal(std::string_view lit)
    {
        if (input_.substr(pos_, lit.size()) != lit)
            return fail("invalid literal");
        pos_ += lit.size();
        return true;
    }

    bool parse_object(uint32_t& out_idx, std::size_t depth)
    {
        if (depth + 1u > kModShopMaxJsonDepth)
            return fail("nesting exceeds depth limit (8)");
        if (!alloc_node(out_idx))
            return false;
        doc_.nodes[out_idx].kind = JsonNode::Kind::object_val;
        ++pos_; // '{'
        skip_ws();
        if (pos_ < input_.size() && input_[pos_] == '}') {
            ++pos_;
            return true;
        }

        std::vector<std::string> keys;
        std::vector<uint32_t> vals;
        for (;;) {
            skip_ws();
            if (pos_ >= input_.size() || input_[pos_] != '"')
                return fail("expected object key");
            std::string key;
            if (!parse_string(key, true))
                return false;
            if (key == "__proto__")
                return fail("forbidden key '__proto__'");
            for (const auto& existing : keys) {
                if (existing == key)
                    return fail("duplicate JSON object key");
            }
            skip_ws();
            if (pos_ >= input_.size() || input_[pos_] != ':')
                return fail("expected ':'");
            ++pos_;
            skip_ws();
            uint32_t val_idx = 0u;
            if (!parse_value(val_idx, depth + 1u))
                return false;
            keys.push_back(std::move(key));
            vals.push_back(val_idx);
            skip_ws();
            if (pos_ < input_.size() && input_[pos_] == ',') {
                ++pos_;
                continue;
            }
            if (pos_ >= input_.size() || input_[pos_] != '}')
                return fail("expected '}'");
            ++pos_;
            doc_.nodes[out_idx].keys = std::move(keys);
            doc_.nodes[out_idx].children = std::move(vals);
            return true;
        }
    }

    bool parse_array(uint32_t& out_idx, std::size_t depth)
    {
        if (depth + 1u > kModShopMaxJsonDepth)
            return fail("nesting exceeds depth limit (8)");
        if (!alloc_node(out_idx))
            return false;
        doc_.nodes[out_idx].kind = JsonNode::Kind::array_val;
        ++pos_; // '['
        skip_ws();
        if (pos_ < input_.size() && input_[pos_] == ']') {
            ++pos_;
            return true;
        }

        std::vector<uint32_t> items;
        for (;;) {
            skip_ws();
            uint32_t item_idx = 0u;
            if (!parse_value(item_idx, depth + 1u))
                return false;
            items.push_back(item_idx);
            skip_ws();
            if (pos_ < input_.size() && input_[pos_] == ',') {
                ++pos_;
                continue;
            }
            if (pos_ >= input_.size() || input_[pos_] != ']')
                return fail("expected ']'");
            ++pos_;
            doc_.nodes[out_idx].children = std::move(items);
            return true;
        }
    }

    bool parse_hex4(uint32_t& out)
    {
        if (pos_ + 4u > input_.size())
            return fail("truncated unicode escape");
        out = 0u;
        for (int i = 0; i < 4; ++i) {
            const int nib = hex_nibble(input_[pos_++]);
            if (nib < 0)
                return fail("invalid hex digit in unicode escape");
            out = (out << 4u) | static_cast<uint32_t>(nib);
        }
        return true;
    }

    bool parse_string(std::string& out, bool is_key)
    {
        out.clear();
        if (pos_ >= input_.size() || input_[pos_] != '"')
            return fail("expected '\"'");
        ++pos_;
        while (pos_ < input_.size()) {
            const auto ch = static_cast<unsigned char>(input_[pos_++]);
            if (ch == '"')
                return true;
            if (ch < 0x20u)
                return fail("unescaped control character in string");
            if (ch != '\\') {
                out.push_back(static_cast<char>(ch));
                continue;
            }
            if (pos_ >= input_.size())
                return fail("truncated escape sequence");
            const char esc = input_[pos_++];
            switch (esc) {
            case '"': out.push_back('"'); break;
            case '\\': out.push_back('\\'); break;
            case '/': out.push_back('/'); break;
            case 'b': out.push_back('\b'); break;
            case 'f': out.push_back('\f'); break;
            case 'n': out.push_back('\n'); break;
            case 'r': out.push_back('\r'); break;
            case 't': out.push_back('\t'); break;
            case 'u': {
                uint32_t cp = 0u;
                if (!parse_hex4(cp))
                    return false;
                if (cp >= 0xD800u && cp <= 0xDBFFu) {
                    if (pos_ + 1u >= input_.size() || input_[pos_] != '\\' ||
                        input_[pos_ + 1u] != 'u') {
                        return fail("missing low surrogate");
                    }
                    pos_ += 2u;
                    uint32_t low = 0u;
                    if (!parse_hex4(low))
                        return false;
                    if (low < 0xDC00u || low > 0xDFFFu)
                        return fail("invalid low surrogate");
                    cp = 0x10000u + ((cp - 0xD800u) << 10u) + (low - 0xDC00u);
                } else if (cp >= 0xDC00u && cp <= 0xDFFFu) {
                    return fail("isolated low surrogate");
                }
                if (cp == 0u && is_key)
                    return fail("NUL code point not allowed in key");
                append_utf8_cp(out, cp);
                break;
            }
            default:
                return fail("invalid escape sequence");
            }
        }
        return fail("unterminated string");
    }

    bool parse_number(std::string& out)
    {
        const std::size_t start = pos_;
        if (pos_ < input_.size() && input_[pos_] == '-')
            ++pos_;
        if (pos_ >= input_.size())
            return fail("truncated number");
        if (input_[pos_] == '0') {
            ++pos_;
        } else if (input_[pos_] >= '1' && input_[pos_] <= '9') {
            while (pos_ < input_.size() && is_ascii_digit(input_[pos_]))
                ++pos_;
        } else {
            return fail("invalid number");
        }
        if (pos_ < input_.size() && input_[pos_] == '.') {
            ++pos_;
            const std::size_t frac = pos_;
            while (pos_ < input_.size() && is_ascii_digit(input_[pos_]))
                ++pos_;
            if (pos_ == frac)
                return fail("fraction missing digits");
        }
        if (pos_ < input_.size() && (input_[pos_] == 'e' || input_[pos_] == 'E')) {
            ++pos_;
            if (pos_ < input_.size() && (input_[pos_] == '+' || input_[pos_] == '-'))
                ++pos_;
            const std::size_t exp = pos_;
            while (pos_ < input_.size() && is_ascii_digit(input_[pos_]))
                ++pos_;
            if (pos_ == exp)
                return fail("exponent missing digits");
        }
        out.assign(input_.substr(start, pos_ - start));
        return true;
    }

    std::string_view input_;
    JsonDoc& doc_;
    std::size_t pos_ = 0u;
    std::string error_;
};

bool parse_strict_i64(const JsonNode& node, int64_t& out) noexcept
{
    if (node.kind != JsonNode::Kind::number_val)
        return false;
    const std::string& t = node.text;
    if (t.find('.') != std::string::npos || t.find('e') != std::string::npos ||
        t.find('E') != std::string::npos) {
        return false;
    }
    int64_t val = 0;
    const auto res = std::from_chars(t.data(), t.data() + t.size(), val);
    if (res.ec != std::errc{} || res.ptr != t.data() + t.size())
        return false;
    out = val;
    return true;
}

bool parse_strict_u32(const JsonNode& node, uint32_t& out) noexcept
{
    if (node.kind == JsonNode::Kind::string_val) {
        if (node.text.empty())
            return false;
        out = resolve_hash_string(node.text);
        return out != 0u;
    }
    if (node.kind == JsonNode::Kind::number_val) {
        int64_t v = 0;
        if (!parse_strict_i64(node, v) || v < 0 || v > 0xFFFFFFFFll)
            return false;
        out = static_cast<uint32_t>(v);
        return out != 0u;
    }
    return false;
}

bool parse_strict_finite_double(const JsonNode& node, double& out) noexcept
{
    if (node.kind != JsonNode::Kind::number_val || node.text.empty())
        return false;
    char* end = nullptr;
    errno = 0;
    const double val = std::strtod(node.text.c_str(), &end);
    if (errno == ERANGE || end != node.text.c_str() + node.text.size() || !std::isfinite(val))
        return false;
    out = val;
    return true;
}

bool read_file_bounded(const std::filesystem::path& path,
                       std::size_t max_bytes,
                       std::string& out,
                       std::string& error)
{
    std::error_code ec;
    const auto status = std::filesystem::symlink_status(path, ec);
    if (ec) {
        error = "cannot inspect file: " + ec.message();
        return false;
    }
    if (std::filesystem::is_symlink(status) || vise::mod_package::is_link_or_reparse_point(path)) {
        error = "file must not be a symlink or reparse point";
        return false;
    }
    if (!std::filesystem::is_regular_file(status)) {
        error = "not a regular file";
        return false;
    }
    std::ifstream in(path, std::ios::binary);
    if (!in) {
        error = "cannot open file";
        return false;
    }
    out.clear();
    char buf[4096];
    while (in) {
        in.read(buf, sizeof(buf));
        const auto got = static_cast<std::size_t>(in.gcount());
        if (got == 0u)
            break;
        if (out.size() + got > max_bytes) {
            error = "file exceeds 64 KiB cap";
            return false;
        }
        out.append(buf, got);
    }
    if (in.bad()) {
        error = "read error";
        return false;
    }
    return true;
}

bool has_block_kind(const PsoTables& table, uint32_t kind) noexcept
{
    if (table.blocks == nullptr)
        return false;
    for (uint16_t i = 0u; i < table.block_count; ++i) {
        if (table.blocks[i].kind == kind && table.blocks[i].size > 0u && table.blocks[i].at != nullptr)
            return true;
    }
    return false;
}

#if (defined(_WIN32) && (defined(_M_X64) || defined(__x86_64__))) || defined(PENGVIN_NATIVE)
std::atomic<ModShopRegistry*> g_active_modshop_registry{nullptr};

void* win32_lifetime_alloc(std::size_t bytes, void*) noexcept
{
    if (bytes == 0u)
        return nullptr;
#ifdef _WIN32
    return VirtualAlloc(nullptr, bytes, MEM_COMMIT | MEM_RESERVE, PAGE_READWRITE);
#else
    void* p = ::mmap(nullptr, bytes, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
    return p == MAP_FAILED ? nullptr : p;
#endif
}

struct PrologueReadCtx {
    const void* src;
    uint8_t* dst;
    std::size_t len;
};

void prologue_read_thunk(void* user)
{
    auto* ctx = static_cast<PrologueReadCtx*>(user);
    std::memcpy(ctx->dst, ctx->src, ctx->len);
}

bool read_code_guarded(const void* code, std::span<uint8_t> out) noexcept
{
    if (code == nullptr || out.empty())
        return false;
#if defined(PENGVIN_NATIVE)
    return pengvin_vise_title_code(code, out.data(), out.size());
#else
    PrologueReadCtx ctx{code, out.data(), out.size()};
    const FaultReport report = invoke_guarded(&prologue_read_thunk, &ctx);
    return !report.faulted;
#endif
}
#endif

} // namespace

bool modshop_prologue_matches(const void* code,
                              std::size_t code_size,
                              std::span<const uint8_t> expected) noexcept
{
    if (code == nullptr || expected.empty() || code_size < expected.size())
        return false;
    return std::memcmp(code, expected.data(), expected.size()) == 0;
}

bool pso_view_game_table(void* game_tables, PsoTables& view) noexcept
{
    view = PsoTables{};
    if (game_tables == nullptr)
        return false;

    const auto* raw = static_cast<const uint8_t*>(game_tables);
    const uint64_t root = load_u64(raw + kPsoGameTablesRootOff);
    const auto* shapes = static_cast<const PsoShape*>(load_ptr(raw + kPsoGameTablesShapesOff));
    auto* blocks = static_cast<PsoBlock*>(load_ptr(raw + kPsoGameTablesBlocksOff));
    const uint16_t shape_count = load_u16(raw + kPsoGameTablesShapeCntOff);
    const uint16_t block_count = load_u16(raw + kPsoGameTablesBlockCntOff);

    if (blocks == nullptr || shapes == nullptr || block_count == 0u || shape_count == 0u)
        return false;
    if (!pso_is_ref(root))
        return false;

    int root_block = -1;
    uint64_t root_off = 0u;
    pso_ref_decode(root, root_block, root_off);
    if (root_block < 0 || root_block >= static_cast<int>(block_count))
        return false;

    view.root = root;
    view.shapes = shapes;
    view.shape_count = shape_count;
    view.blocks = blocks;
    view.block_count = block_count;
    view.game_tables = game_tables;
    return true;
}

void PsoCommit::put_back(bool restore_headers) noexcept
{
    if (table == nullptr && game_tables == nullptr)
        return;

    PsoBlock* current_blocks = nullptr;
    if (game_tables != nullptr) {
        const auto* raw = static_cast<const uint8_t*>(game_tables);
        current_blocks = static_cast<PsoBlock*>(load_ptr(raw + kPsoGameTablesBlocksOff));
    } else {
        current_blocks = table->blocks;
    }

    if (current_blocks != published)
        return;

    if (restore_headers && undo != nullptr) {
        for (int i = undo_count - 1; i >= 0; --i) {
            if (undo[i].where != nullptr && undo[i].size > 0u && undo[i].size <= 16u)
                std::memcpy(undo[i].where, undo[i].bytes, undo[i].size);
        }
    }

    if (table != nullptr) {
        table->blocks = old_blocks;
        table->block_count = old_count;
    }
    if (game_tables != nullptr) {
        auto* raw = static_cast<uint8_t*>(game_tables);
        store_ptr(raw + kPsoGameTablesBlocksOff, old_blocks);
        store_u16(raw + kPsoGameTablesBlockCntOff, old_count);
    }
}

PsoTableEditor::PsoTableEditor(PsoTables& table) noexcept
    : table_(table)
{
    if ((table_.blocks == nullptr && table_.block_count > 0u) ||
        (table_.shapes == nullptr && table_.shape_count > 0u) ||
        table_.blocks == nullptr || table_.shapes == nullptr ||
        table_.block_count == 0u || table_.shape_count == 0u) {
        fail("truncated or null PSO tables header");
        return;
    }
    if (!pso_is_ref(table_.root)) {
        fail("PSO root is not a valid reference");
        return;
    }
    int root_block = -1;
    uint64_t root_off = 0u;
    pso_ref_decode(table_.root, root_block, root_off);
    if (root_block < 0 || root_block >= static_cast<int>(table_.block_count)) {
        fail("PSO root block out of range");
        return;
    }
    if (table_.blocks[root_block].at == nullptr || root_off > table_.blocks[root_block].size) {
        fail("PSO root offset out of range");
        return;
    }
}

void PsoTableEditor::fail(const char* reason) noexcept
{
    if (!failed_) {
        failed_ = true;
        copy_cstr_truncated(failure_reason_, sizeof(failure_reason_),
                            reason != nullptr ? reason : "PSO table edit failed");
    }
}

void PsoTableEditor::clear_scratch() noexcept
{
    grown_.clear();
    grown_.shrink_to_fit();
    changes_.clear();
    changes_.shrink_to_fit();
    staged_price_sites_.clear();
    current_record_prices_.clear();
}

const PsoShape* PsoTableEditor::find_shape(uint32_t shape_hash) const noexcept
{
    if (table_.shapes == nullptr)
        return nullptr;
    for (uint16_t i = 0u; i < table_.shape_count; ++i) {
        if (table_.shapes[i].name == shape_hash)
            return &table_.shapes[i];
    }
    return nullptr;
}

const PsoMember* PsoTableEditor::find_member(const PsoShape& shape,
                                             uint32_t member_hash) const noexcept
{
    if (shape.members == nullptr)
        return nullptr;
    for (uint16_t i = 0u; i < shape.count; ++i) {
        if (shape.members[i].name == member_hash)
            return &shape.members[i];
    }
    return nullptr;
}

const PsoMember* PsoTableEditor::first_field(const PsoShape& shape) const noexcept
{
    if (shape.members == nullptr)
        return nullptr;
    for (uint16_t i = 0u; i < shape.count; ++i) {
        if (shape.members[i].name != kModShopMemberSkipName)
            return &shape.members[i];
    }
    return nullptr;
}

bool PsoTableEditor::valid_block(int block) const noexcept
{
    if (block < 0)
        return false;
    const auto total = static_cast<std::size_t>(table_.block_count) + grown_.size();
    return static_cast<std::size_t>(block) < total;
}

uint32_t PsoTableEditor::block_kind(int block) const noexcept
{
    if (!valid_block(block))
        return 0u;
    if (block < static_cast<int>(table_.block_count))
        return table_.blocks[block].kind;
    return grown_[static_cast<std::size_t>(block - static_cast<int>(table_.block_count))].kind;
}

uint32_t PsoTableEditor::block_size(int block) const noexcept
{
    if (!valid_block(block))
        return 0u;
    if (block < static_cast<int>(table_.block_count))
        return table_.blocks[block].size;
    return static_cast<uint32_t>(
        grown_[static_cast<std::size_t>(block - static_cast<int>(table_.block_count))].data.size());
}

bool PsoTableEditor::read_now(int block, uint64_t offset, void* out, std::size_t size)
{
    if (failed_)
        return false;
    if (size == 0u)
        return true;
    if (out == nullptr || !valid_block(block)) {
        fail("read_now: invalid block or null output");
        return false;
    }

    if (block >= static_cast<int>(table_.block_count)) {
        const auto& g = grown_[static_cast<std::size_t>(block - static_cast<int>(table_.block_count))];
        if (offset > g.data.size() || size > g.data.size() - offset) {
            fail("read_now: offset out of grown block bounds");
            return false;
        }
        std::memcpy(out, g.data.data() + static_cast<std::size_t>(offset), size);
        return true;
    }

    const PsoBlock& b = table_.blocks[block];
    if (b.at == nullptr || offset > b.size || size > static_cast<std::size_t>(b.size) - offset) {
        fail("read_now: offset out of original block bounds");
        return false;
    }
    std::memcpy(out, b.at + static_cast<std::size_t>(offset), size);

    auto* dst = static_cast<uint8_t*>(out);
    const uint64_t read_end = offset + static_cast<uint64_t>(size);
    for (const auto& ch : changes_) {
        if (ch.block != block)
            continue;
        const uint64_t ch_end = ch.offset + static_cast<uint64_t>(ch.size);
        if (ch_end <= offset || ch.offset >= read_end)
            continue;
        if (ch.offset < offset || ch_end > read_end) {
            fail("read_now: read window straddles staged change");
            return false;
        }
        std::memcpy(dst + static_cast<std::size_t>(ch.offset - offset), ch.bytes, ch.size);
    }
    return true;
}

bool PsoTableEditor::read_list_from_bytes(const PsoShape& parent_shape,
                                          const uint8_t* record_bytes,
                                          const PsoMember& member,
                                          PsoListView& out)
{
    out = PsoListView{};
    if (!pso_is_list_type(member.type)) {
        fail("member is not a PSO list type");
        return false;
    }

    uint64_t ref = 0u;
    uint32_t count = 0u;
    uint64_t rel_hdr_off = member.offset;
    uint8_t hdr_size = 12u;

    if (member.type == 82u) {
        hdr_size = 12u;
        if (rel_hdr_off + hdr_size > parent_shape.size) {
            fail("type 82 list header out of record bounds");
            return false;
        }
        ref = load_u64(record_bytes + rel_hdr_off);
        count = load_u16(record_bytes + rel_hdr_off + 8u);
    } else if (member.type == 92u) {
        hdr_size = 16u;
        if (rel_hdr_off + hdr_size > parent_shape.size) {
            fail("type 92 list header out of record bounds");
            return false;
        }
        count = load_u32(record_bytes + rel_hdr_off);
        ref = load_u64(record_bytes + rel_hdr_off + 8u);
    } else {
        // type 113: header at member.offset + 8, 12-byte packing identical to type 82
        hdr_size = 12u;
        rel_hdr_off = static_cast<uint64_t>(member.offset) + 8u;
        if (rel_hdr_off + hdr_size > parent_shape.size) {
            fail("type 113 list header out of record bounds");
            return false;
        }
        ref = load_u64(record_bytes + rel_hdr_off);
        count = load_u16(record_bytes + rel_hdr_off + 8u);
    }

    out.list_type = member.type;
    out.header_size = hdr_size;
    out.header_off = rel_hdr_off;
    out.ref = ref;
    out.count = count;

    if (!pso_is_ref(ref)) {
        if (count != 0u) {
            fail("non-zero list count with empty ref");
            return false;
        }
        out.empty = true;
        return true;
    }

    int elem_block = -1;
    uint64_t elem_off = 0u;
    pso_ref_decode(ref, elem_block, elem_off);
    if (!valid_block(elem_block)) {
        fail("list ref points to out-of-range block");
        return false;
    }

    uint32_t stride = 0u;
    uint32_t elem_shape_hash = 0u;
    bool is_refs = false;

    if (member.type == 113u) {
        const uint32_t kind = block_kind(elem_block);
        const PsoShape* es = find_shape(kind);
        if (es == nullptr || es->size == 0u) {
            fail("type 113 list element block shape missing");
            return false;
        }
        stride = es->size;
        elem_shape_hash = es->name;
    } else {
        if (parent_shape.members == nullptr || member.element >= parent_shape.count) {
            fail("list element member index out of range");
            return false;
        }
        const PsoMember& em = parent_shape.members[member.element];
        if (em.type == 5u) {
            const PsoShape* es = find_shape(em.extra);
            if (es == nullptr || es->size == 0u) {
                fail("list element struct shape missing");
                return false;
            }
            stride = es->size;
            elem_shape_hash = em.extra;
        } else if (em.type == 7u || em.type == 66u) {
            stride = 8u;
            is_refs = true;
        } else if (pso_is_list_type(em.type)) {
            fail("nested list elements are not supported");
            return false;
        } else {
            stride = pso_plain_size(em.type);
            if (stride == 0u) {
                fail("unknown list element scalar type");
                return false;
            }
        }
    }

    const uint32_t bsize = block_size(elem_block);
    const uint64_t total_bytes = static_cast<uint64_t>(count) * static_cast<uint64_t>(stride);
    if (elem_off > bsize || total_bytes > static_cast<uint64_t>(bsize) - elem_off) {
        fail("list elements exceed target block bounds");
        return false;
    }

    out.elem_block = elem_block;
    out.elem_off = elem_off;
    out.stride = stride;
    out.elem_shape = elem_shape_hash;
    out.elem_kind = block_kind(elem_block);
    out.is_refs = is_refs;
    out.empty = false;
    return true;
}

bool PsoTableEditor::list_view(uint32_t shape_hash, int block, uint64_t record_off,
                               uint32_t list_name, PsoListView& out)
{
    out = PsoListView{};
    if (failed_)
        return false;
    const PsoShape* shape = find_shape(shape_hash);
    if (shape == nullptr || shape->size == 0u) {
        fail("list_view: parent shape missing");
        return false;
    }
    const PsoMember* member = find_member(*shape, list_name);
    if (member == nullptr) {
        fail("list_view: list member missing");
        return false;
    }
    std::vector<uint8_t> rec(shape->size);
    if (!read_now(block, record_off, rec.data(), rec.size()))
        return false;
    if (!read_list_from_bytes(*shape, rec.data(), *member, out))
        return false;
    out.header_off += record_off;
    return true;
}

bool PsoTableEditor::find_key(uint32_t shape_hash, int block, uint64_t record_off,
                              uint32_t list_name, uint64_t key, uint32_t* out_index)
{
    if (out_index != nullptr)
        *out_index = 0u;
    PsoListView view{};
    if (!list_view(shape_hash, block, record_off, list_name, view))
        return false;
    if (view.empty || view.count == 0u)
        return false;
    if (view.stride < 8u) {
        fail("find_key: list stride smaller than u64 key");
        return false;
    }

    uint32_t lo = 0u;
    uint32_t hi = view.count;
    while (lo < hi) {
        const uint32_t mid = lo + (hi - lo) / 2u;
        uint8_t key_bytes[8]{};
        if (!read_now(view.elem_block,
                      view.elem_off + static_cast<uint64_t>(mid) * view.stride,
                      key_bytes, sizeof(key_bytes))) {
            return false;
        }
        const uint64_t mid_key = load_u64(key_bytes);
        if (mid_key < key)
            lo = mid + 1u;
        else
            hi = mid;
    }
    if (out_index != nullptr)
        *out_index = lo;
    if (lo < view.count) {
        uint8_t key_bytes[8]{};
        if (!read_now(view.elem_block,
                      view.elem_off + static_cast<uint64_t>(lo) * view.stride,
                      key_bytes, sizeof(key_bytes))) {
            return false;
        }
        return load_u64(key_bytes) == key;
    }
    return false;
}

void PsoTableEditor::find_places_impl(const PsoShape& shape, int block, uint64_t offset,
                                      uint32_t target_shape, std::vector<RecordPlace>& out,
                                      int depth, int max_depth)
{
    if (failed_ || depth >= max_depth)
        return;
    if (shape.name == target_shape) {
        out.push_back(RecordPlace{shape.name, block, offset});
    }
    if (shape.members == nullptr)
        return;
    for (uint16_t i = 0u; i < shape.count; ++i) {
        const PsoMember& m = shape.members[i];
        if (m.name == kModShopMemberSkipName)
            continue;
        if (m.type == 5u) {
            const PsoShape* sub = find_shape(m.extra);
            if (sub != nullptr && m.offset + sub->size <= shape.size) {
                find_places_impl(*sub, block, offset + m.offset, target_shape, out, depth + 1,
                                 max_depth);
            }
        } else if (m.type == 7u) {
            if (m.offset + 8u <= shape.size) {
                uint8_t ref_bytes[8]{};
                if (!read_now(block, offset + m.offset, ref_bytes, sizeof(ref_bytes)))
                    return;
                const uint64_t ref = load_u64(ref_bytes);
                if (pso_is_ref(ref)) {
                    int b = -1;
                    uint64_t off = 0u;
                    pso_ref_decode(ref, b, off);
                    if (valid_block(b)) {
                        const PsoShape* sub = find_shape(block_kind(b));
                        if (sub != nullptr && off + sub->size <= block_size(b)) {
                            find_places_impl(*sub, b, off, target_shape, out, depth + 1, max_depth);
                        }
                    }
                }
            }
        }
    }
}

void PsoTableEditor::find_places(uint32_t shape_hash, int block, uint64_t record_off,
                                 uint32_t target_shape, std::vector<RecordPlace>& out,
                                 int max_depth)
{
    out.clear();
    if (failed_)
        return;
    const PsoShape* shape = find_shape(shape_hash);
    if (shape == nullptr) {
        fail("find_places: root shape missing");
        return;
    }
    find_places_impl(*shape, block, record_off, target_shape, out, 0, max_depth);
}

uint64_t PsoTableEditor::append(uint32_t kind, const void* data, std::size_t size)
{
    if (failed_)
        return 0u;

    int grown_idx = -1;
    for (std::size_t i = 0u; i < grown_.size(); ++i) {
        if (grown_[i].kind == kind) {
            grown_idx = static_cast<int>(i);
            break;
        }
    }
    if (grown_idx < 0) {
        if (grown_.size() >= kPsoMaxGrownKinds) {
            fail("append: grown block kind limit (64) exceeded");
            return 0u;
        }
        const uint32_t new_total = static_cast<uint32_t>(table_.block_count) +
                                   static_cast<uint32_t>(grown_.size()) + 1u;
        if (new_total > kPsoMaxBlockCount) {
            fail("append: total block count exceeds 65535");
            return 0u;
        }
        grown_idx = static_cast<int>(grown_.size());
        grown_.push_back(GrownBlock{kind, {}});
    }

    // Copy source bytes first in case `data` aliases this grown buffer.
    std::vector<uint8_t> local_copy;
    if (data != nullptr && size > 0u) {
        local_copy.resize(size);
        std::memcpy(local_copy.data(), data, size);
    }

    auto& g = grown_[static_cast<std::size_t>(grown_idx)];
    const uint64_t old_size = g.data.size();
    if (size > static_cast<std::size_t>(std::numeric_limits<uint32_t>::max()) - old_size) {
        fail("append: grown block exceeds uint32 byte limit");
        return 0u;
    }

    const int encoded_block = static_cast<int>(table_.block_count) + grown_idx;
    if (!pso_ref_valid(encoded_block, old_size)) {
        fail("append: encoded reference overflows 20-bit block or 36-bit offset");
        return 0u;
    }

    const std::size_t needed = static_cast<std::size_t>(old_size) + size;
    if (needed > g.data.capacity()) {
        const std::size_t cap = needed <= (std::numeric_limits<std::size_t>::max() - 4096u) / 2u
                                    ? needed * 2u + 4096u
                                    : needed;
        g.data.reserve(cap);
    }
    if (size > 0u) {
        if (!local_copy.empty()) {
            g.data.insert(g.data.end(), local_copy.begin(), local_copy.end());
        } else {
            g.data.resize(needed, 0u);
        }
    }

    return pso_ref_encode(encoded_block, old_size);
}

void PsoTableEditor::change(int block, uint64_t offset, const void* bytes, uint8_t size)
{
    if (failed_)
        return;
    if (bytes == nullptr || size == 0u || !valid_block(block)) {
        fail("change: invalid block, pointer, or zero size");
        return;
    }

    if (block >= static_cast<int>(table_.block_count)) {
        auto& g = grown_[static_cast<std::size_t>(block - static_cast<int>(table_.block_count))];
        if (offset > g.data.size() || size > g.data.size() - offset) {
            fail("change: offset out of grown block bounds");
            return;
        }
        std::memcpy(g.data.data() + static_cast<std::size_t>(offset), bytes, size);
        return;
    }

    if (size > 16u) {
        fail("change: original block mutation exceeds 16 bytes");
        return;
    }
    const PsoBlock& b = table_.blocks[block];
    if (b.at == nullptr || offset > b.size || size > static_cast<std::size_t>(b.size) - offset) {
        fail("change: offset out of original block bounds");
        return;
    }

    uint8_t* where = b.at + static_cast<std::size_t>(offset);
    const uint64_t end = offset + static_cast<uint64_t>(size);
    for (auto& existing : changes_) {
        if (existing.block != block)
            continue;
        if (existing.offset == offset && existing.size == size) {
            std::memcpy(existing.bytes, bytes, size);
            return;
        }
        const uint64_t ex_end = existing.offset + static_cast<uint64_t>(existing.size);
        if (!(ex_end <= offset || existing.offset >= end)) {
            fail("change: overlapping staged changes with different spans");
            return;
        }
    }

    PendingChange ch{};
    ch.where = where;
    ch.block = block;
    ch.offset = offset;
    ch.size = size;
    std::memcpy(ch.bytes, bytes, size);
    changes_.push_back(ch);
}

bool PsoTableEditor::write_list_header(int block, uint64_t header_off, uint8_t list_type,
                                       uint64_t ref, uint32_t count)
{
    if (list_type == 82u || list_type == 113u) {
        if (count > 65535u) {
            fail("list count exceeds uint16 limit");
            return false;
        }
        uint8_t hdr[12]{};
        store_u64(hdr, ref);
        store_u16(hdr + 8u, static_cast<uint16_t>(count));
        store_u16(hdr + 10u, static_cast<uint16_t>(count));
        change(block, header_off, hdr, 12u);
        return !failed_;
    }
    if (list_type == 92u) {
        uint8_t hdr[16]{};
        store_u32(hdr, count);
        store_u32(hdr + 4u, count);
        store_u64(hdr + 8u, ref);
        change(block, header_off, hdr, 16u);
        return !failed_;
    }
    fail("unsupported list type");
    return false;
}

void PsoTableEditor::insert(uint32_t shape_hash, int block, uint64_t record_off,
                            uint32_t list_name, uint32_t index,
                            const void* elements, uint32_t count)
{
    if (failed_)
        return;
    PsoListView view{};
    if (!list_view(shape_hash, block, record_off, list_name, view))
        return;
    if (view.empty || !pso_is_ref(view.ref)) {
        fail("insert: cannot insert into empty list");
        return;
    }
    if (index > view.count) {
        fail("insert: index exceeds list count");
        return;
    }
    if (count == 0u)
        return;
    if (elements == nullptr) {
        fail("insert: null elements pointer");
        return;
    }

    const uint64_t new_count64 = static_cast<uint64_t>(view.count) + static_cast<uint64_t>(count);
    if ((view.list_type == 82u || view.list_type == 113u) && new_count64 > 65535ull) {
        fail("insert: type 82/113 list count exceeds 65535");
        return;
    }
    if (new_count64 > 0xFFFFFFFFull) {
        fail("insert: list count exceeds uint32");
        return;
    }

    const uint64_t add_bytes64 = static_cast<uint64_t>(count) * static_cast<uint64_t>(view.stride);
    const uint64_t old_bytes64 = static_cast<uint64_t>(view.count) * static_cast<uint64_t>(view.stride);
    if (add_bytes64 > std::numeric_limits<uint32_t>::max() ||
        old_bytes64 > std::numeric_limits<uint32_t>::max() - add_bytes64) {
        fail("insert: list byte size overflow");
        return;
    }

    // Copy input elements first in case they alias a grown buffer.
    std::vector<uint8_t> elem_copy(static_cast<std::size_t>(add_bytes64));
    std::memcpy(elem_copy.data(), elements, elem_copy.size());

    const std::size_t split_bytes = static_cast<std::size_t>(index) * view.stride;
    const std::size_t tail_bytes = static_cast<std::size_t>(view.count - index) * view.stride;

    uint64_t new_ref = view.ref;
    int target_grown_idx = -1;
    uint64_t target_elem_off = 0u;

    const bool can_extend_in_place =
        view.elem_block >= static_cast<int>(table_.block_count) &&
        (view.elem_off + old_bytes64) ==
            grown_[static_cast<std::size_t>(view.elem_block - static_cast<int>(table_.block_count))]
                .data.size();

    if (can_extend_in_place) {
        target_grown_idx = view.elem_block - static_cast<int>(table_.block_count);
        auto& g = grown_[static_cast<std::size_t>(target_grown_idx)];
        if (add_bytes64 > std::numeric_limits<uint32_t>::max() - g.data.size()) {
            fail("insert: grown buffer size overflow");
            return;
        }
        const std::size_t base = static_cast<std::size_t>(view.elem_off);
        const std::size_t needed = g.data.size() + elem_copy.size();
        if (needed > g.data.capacity()) {
            const std::size_t cap = needed <= (std::numeric_limits<std::size_t>::max() - 4096u) / 2u
                                        ? needed * 2u + 4096u
                                        : needed;
            g.data.reserve(cap);
        }
        g.data.resize(needed);
        if (tail_bytes > 0u) {
            std::memmove(g.data.data() + base + split_bytes + elem_copy.size(),
                         g.data.data() + base + split_bytes, tail_bytes);
        }
        std::memcpy(g.data.data() + base + split_bytes, elem_copy.data(), elem_copy.size());
        target_elem_off = view.elem_off + split_bytes;
    } else {
        std::vector<uint8_t> combined(static_cast<std::size_t>(old_bytes64 + add_bytes64));
        if (old_bytes64 > 0u) {
            std::vector<uint8_t> old_data(static_cast<std::size_t>(old_bytes64));
            if (!read_now(view.elem_block, view.elem_off, old_data.data(), old_data.size()))
                return;
            if (split_bytes > 0u)
                std::memcpy(combined.data(), old_data.data(), split_bytes);
            if (tail_bytes > 0u) {
                std::memcpy(combined.data() + split_bytes + elem_copy.size(),
                            old_data.data() + split_bytes, tail_bytes);
            }
        }
        std::memcpy(combined.data() + split_bytes, elem_copy.data(), elem_copy.size());
        new_ref = append(view.elem_kind, combined.data(), combined.size());
        if (failed_)
            return;
        int nb = -1;
        uint64_t noff = 0u;
        pso_ref_decode(new_ref, nb, noff);
        target_grown_idx = nb - static_cast<int>(table_.block_count);
        target_elem_off = noff + split_bytes;
    }

    if (!current_record_prices_.empty() && count == 1u && target_grown_idx >= 0) {
        for (const auto& rp : current_record_prices_) {
            staged_price_sites_.push_back(PsoPricePatchSite{
                rp.item_hash,
                target_grown_idx,
                target_elem_off + rp.offset_in_record,
                nullptr,
            });
        }
        current_record_prices_.clear();
    }

    (void)write_list_header(block, view.header_off, view.list_type, new_ref,
                            static_cast<uint32_t>(new_count64));
}

void PsoTableEditor::record_price_offset_in_current(uint32_t item_hash, uint32_t offset_in_record)
{
    current_record_prices_.push_back(PendingRecordPrice{item_hash, offset_in_record});
}

uint64_t PsoTableEditor::copy_below(uint64_t ref, const PsoEditRules* rules, int depth)
{
    if (failed_)
        return 0u;
    if (depth > kPsoMaxCopyDepth) {
        fail("copy_below: copy depth limit (20) exceeded");
        return 0u;
    }
    if (!pso_is_ref(ref))
        return ref;

    int b = -1;
    uint64_t off = 0u;
    pso_ref_decode(ref, b, off);
    if (!valid_block(b)) {
        fail("copy_below: reference block out of range");
        return 0u;
    }

    const uint32_t kind = block_kind(b);
    const PsoShape* shape = find_shape(kind);
    if (shape == nullptr || shape->size == 0u) {
        // Target kind has no shape: shared, return original ref unchanged.
        return ref;
    }

    std::vector<uint8_t> buf(shape->size);
    if (!read_now(b, off, buf.data(), buf.size()))
        return 0u;

    const std::size_t saved_price_count = current_record_prices_.size();
    if (!copy_inside(*shape, buf.data(), rules, depth + 1))
        return 0u;

    const uint64_t new_ref = append(shape->name, buf.data(), buf.size());
    if (failed_)
        return 0u;

    // Remap any price offsets recorded during this copy_inside to the appended grown block.
    if (current_record_prices_.size() > saved_price_count) {
        int nb = -1;
        uint64_t noff = 0u;
        pso_ref_decode(new_ref, nb, noff);
        const int gidx = nb - static_cast<int>(table_.block_count);
        for (std::size_t i = saved_price_count; i < current_record_prices_.size(); ++i) {
            staged_price_sites_.push_back(PsoPricePatchSite{
                current_record_prices_[i].item_hash,
                gidx,
                noff + current_record_prices_[i].offset_in_record,
                nullptr,
            });
        }
        current_record_prices_.resize(saved_price_count);
    }

    return new_ref;
}

bool PsoTableEditor::copy_inside(const PsoShape& shape, uint8_t* record_bytes,
                                 const PsoEditRules* rules, int depth)
{
    if (failed_)
        return false;
    if (depth > kPsoMaxCopyDepth) {
        fail("copy_inside: copy depth limit (20) exceeded");
        return false;
    }
    if (record_bytes == nullptr || shape.size == 0u) {
        fail("copy_inside: invalid record buffer");
        return false;
    }

    // Track byte ranges owned by child members (embedded structs, refs, list headers)
    // so outer swaps never double-swap embedded structs or corrupt encoded refs/headers.
    struct SkipSpan {
        uint32_t start;
        uint32_t end;
    };
    std::vector<SkipSpan> swap_skips;

    if (shape.members != nullptr) {
        for (uint16_t i = 0u; i < shape.count; ++i) {
            const PsoMember& m = shape.members[i];
            if (m.name == kModShopMemberSkipName)
                continue;

            if (m.type == 5u) {
                const PsoShape* sub = find_shape(m.extra);
                if (sub == nullptr || sub->size == 0u) {
                    fail("copy_inside: embedded struct shape missing");
                    return false;
                }
                if (static_cast<uint64_t>(m.offset) + sub->size > shape.size) {
                    fail("copy_inside: embedded struct out of record bounds");
                    return false;
                }
                const std::size_t saved_prices = current_record_prices_.size();
                if (!copy_inside(*sub, record_bytes + m.offset, rules, depth + 1))
                    return false;
                for (std::size_t k = saved_prices; k < current_record_prices_.size(); ++k)
                    current_record_prices_[k].offset_in_record += m.offset;
                swap_skips.push_back(SkipSpan{m.offset, m.offset + sub->size});
            } else if (m.type == 7u) {
                if (static_cast<uint64_t>(m.offset) + 8u > shape.size) {
                    fail("copy_inside: ref member out of record bounds");
                    return false;
                }
                const uint64_t ref = load_u64(record_bytes + m.offset);
                if (pso_is_ref(ref)) {
                    const uint64_t cloned = copy_below(ref, rules, depth + 1);
                    if (failed_)
                        return false;
                    store_u64(record_bytes + m.offset, cloned);
                }
                swap_skips.push_back(SkipSpan{m.offset, m.offset + 8u});
            } else if (pso_is_list_type(m.type)) {
                PsoListView view{};
                if (!read_list_from_bytes(shape, record_bytes, m, view))
                    return false;
                if (!view.empty && view.count > 0u) {
                    const uint64_t total_bytes64 =
                        static_cast<uint64_t>(view.count) * static_cast<uint64_t>(view.stride);
                    if (total_bytes64 > std::numeric_limits<uint32_t>::max()) {
                        fail("copy_inside: cloned list byte size overflow");
                        return false;
                    }
                    std::vector<uint8_t> elems(static_cast<std::size_t>(total_bytes64));
                    if (!read_now(view.elem_block, view.elem_off, elems.data(), elems.size()))
                        return false;

                    struct PendingListPrice {
                        uint32_t item_hash;
                        uint64_t offset_in_elems;
                    };
                    std::vector<PendingListPrice> list_prices;

                    if (view.elem_shape != 0u) {
                        const PsoShape* es = find_shape(view.elem_shape);
                        if (es == nullptr) {
                            fail("copy_inside: list element shape missing");
                            return false;
                        }
                        for (uint32_t e = 0u; e < view.count; ++e) {
                            const std::size_t saved = current_record_prices_.size();
                            if (!copy_inside(*es, elems.data() + static_cast<std::size_t>(e) * view.stride,
                                             rules, depth + 1)) {
                                return false;
                            }
                            for (std::size_t p = saved; p < current_record_prices_.size(); ++p) {
                                list_prices.push_back(PendingListPrice{
                                    current_record_prices_[p].item_hash,
                                    static_cast<uint64_t>(e) * view.stride +
                                        current_record_prices_[p].offset_in_record,
                                });
                            }
                            current_record_prices_.resize(saved);
                        }
                    } else if (view.is_refs) {
                        for (uint32_t e = 0u; e < view.count; ++e) {
                            uint8_t* slot = elems.data() + static_cast<std::size_t>(e) * 8u;
                            const uint64_t er = load_u64(slot);
                            if (pso_is_ref(er)) {
                                const uint64_t cloned = copy_below(er, rules, depth + 1);
                                if (failed_)
                                    return false;
                                store_u64(slot, cloned);
                            }
                        }
                    } else if (rules != nullptr) {
                        if (rules->swaps != nullptr && rules->swap_count > 0) {
                            for (std::size_t off = 0u; off + 4u <= elems.size(); off += 4u) {
                                const uint32_t word = load_u32(elems.data() + off);
                                for (int s = 0; s < rules->swap_count; ++s) {
                                    if (word == rules->swaps[s].from) {
                                        store_u32(elems.data() + off, rules->swaps[s].to);
                                        break;
                                    }
                                }
                            }
                        }
                        if (rules->each != nullptr) {
                            for (uint32_t e = 0u; e < view.count; ++e) {
                                rules->each(*this, 0u,
                                            elems.data() + static_cast<std::size_t>(e) * view.stride,
                                            view.stride, rules->user);
                                if (failed_)
                                    return false;
                            }
                        }
                    }

                    const uint64_t new_ref = append(view.elem_kind, elems.data(), elems.size());
                    if (failed_)
                        return false;

                    if (!list_prices.empty()) {
                        int nb = -1;
                        uint64_t noff = 0u;
                        pso_ref_decode(new_ref, nb, noff);
                        const int gidx = nb - static_cast<int>(table_.block_count);
                        for (const auto& lp : list_prices) {
                            staged_price_sites_.push_back(PsoPricePatchSite{
                                lp.item_hash, gidx, noff + lp.offset_in_elems, nullptr});
                        }
                    }

                    if (view.list_type == 82u || view.list_type == 113u) {
                        store_u64(record_bytes + view.header_off, new_ref);
                        store_u16(record_bytes + view.header_off + 8u, static_cast<uint16_t>(view.count));
                        store_u16(record_bytes + view.header_off + 10u, static_cast<uint16_t>(view.count));
                    } else {
                        store_u32(record_bytes + view.header_off, view.count);
                        store_u32(record_bytes + view.header_off + 4u, view.count);
                        store_u64(record_bytes + view.header_off + 8u, new_ref);
                    }
                }
                swap_skips.push_back(SkipSpan{
                    static_cast<uint32_t>(view.header_off),
                    static_cast<uint32_t>(view.header_off + view.header_size),
                });
            } else if (m.type == 12u || m.type == 66u || m.type == 90u) {
                if (static_cast<uint64_t>(m.offset) + 8u > shape.size) {
                    fail("copy_inside: 8-byte shared blob out of record bounds");
                    return false;
                }
                for (std::size_t k = 0u; k < 8u; ++k) {
                    if (record_bytes[m.offset + k] != 0u) {
                        fail("copy_inside: non-zero 8-byte field cannot be shared");
                        return false;
                    }
                }
                swap_skips.push_back(SkipSpan{m.offset, m.offset + 8u});
            } else if (m.type == 68u || (m.type >= 115u && m.type <= 119u)) {
                if (static_cast<uint64_t>(m.offset) + 16u > shape.size) {
                    fail("copy_inside: 16-byte shared blob out of record bounds");
                    return false;
                }
                if (m.type == 68u && (record_bytes[m.offset + 15u] & 0x80u) != 0u) {
                    // Bit 0x80 on byte 15 denotes an empty/unowned type-68 field.
                    swap_skips.push_back(SkipSpan{m.offset, m.offset + 16u});
                    continue;
                }
                for (std::size_t k = 0u; k < 16u; ++k) {
                    if (record_bytes[m.offset + k] != 0u) {
                        fail("copy_inside: non-zero 16-byte field cannot be shared");
                        return false;
                    }
                }
                swap_skips.push_back(SkipSpan{m.offset, m.offset + 16u});
            }
        }
    }

    if (rules != nullptr && rules->swaps != nullptr && rules->swap_count > 0) {
        for (uint32_t off = 0u; off + 4u <= shape.size; off += 4u) {
            bool skipped = false;
            for (const auto& sp : swap_skips) {
                if (off < sp.end && off + 4u > sp.start) {
                    skipped = true;
                    break;
                }
            }
            if (skipped)
                continue;
            const uint32_t word = load_u32(record_bytes + off);
            for (int s = 0; s < rules->swap_count; ++s) {
                if (word == rules->swaps[s].from) {
                    store_u32(record_bytes + off, rules->swaps[s].to);
                    break;
                }
            }
        }
    }

    if (rules != nullptr && rules->each != nullptr) {
        rules->each(*this, shape.name, record_bytes, shape.size, rules->user);
        if (failed_)
            return false;
    }

    return true;
}

bool PsoTableEditor::clone_row(uint32_t shape_hash, int block, uint64_t record_off,
                               uint32_t list_name, uint64_t from_key, uint64_t to_key,
                               const PsoEditRules& rules)
{
    if (failed_)
        return false;

    PsoListView view{};
    if (!list_view(shape_hash, block, record_off, list_name, view))
        return false;
    if (view.empty || view.elem_shape == 0u || view.stride < 8u) {
        fail("clone_row: list must be non-empty shaped records with u64 key");
        return false;
    }

    const PsoShape* elem_shape = find_shape(view.elem_shape);
    if (elem_shape == nullptr) {
        fail("clone_row: element shape missing");
        return false;
    }

    uint32_t from_idx = 0u;
    if (!find_key(shape_hash, block, record_off, list_name, from_key, &from_idx)) {
        if (!failed_)
            fail("clone_row: source key not found");
        return false;
    }

    uint32_t to_idx = 0u;
    if (find_key(shape_hash, block, record_off, list_name, to_key, &to_idx)) {
        ++skipped_duplicates_;
        return false;
    }
    if (failed_)
        return false;

    std::vector<uint8_t> row_bytes(view.stride);
    if (!read_now(view.elem_block,
                  view.elem_off + static_cast<uint64_t>(from_idx) * view.stride,
                  row_bytes.data(), row_bytes.size())) {
        return false;
    }

    // Wrap the caller's rules so that swaps run first, offset 0..7 is set to the exact
    // 64-bit to_key, and then caller's `each` callback sees the exact new key.
    struct CloneRuleBridge {
        uint64_t to_key;
        uint32_t root_shape;
        bool key_written;
        PsoEachFn inner_each;
        void* inner_user;
    } bridge{to_key, elem_shape->name, false, rules.each, rules.user};

    PsoEditRules wrapped{};
    wrapped.swaps = rules.swaps;
    wrapped.swap_count = rules.swap_count;
    wrapped.user = &bridge;
    wrapped.each = [](PsoTableEditor& ed, uint32_t sh, uint8_t* bytes, uint32_t sz, void* u) {
        auto* b = static_cast<CloneRuleBridge*>(u);
        if (!b->key_written && sh == b->root_shape && sz >= 8u) {
            store_u64(bytes, b->to_key);
            b->key_written = true;
        }
        if (b->inner_each != nullptr)
            b->inner_each(ed, sh, bytes, sz, b->inner_user);
    };

    current_record_prices_.clear();
    if (!copy_inside(*elem_shape, row_bytes.data(), &wrapped, 0))
        return false;
    store_u64(row_bytes.data(), to_key);

    insert(shape_hash, block, record_off, list_name, to_idx, row_bytes.data(), 1u);
    return !failed_;
}

bool PsoTableEditor::clone_row(uint32_t shape_hash, int block, uint64_t record_off,
                               uint32_t list_name, uint64_t from_key, uint64_t to_key,
                               const PsoSwap* swaps, int swap_count)
{
    PsoEditRules rules{};
    rules.swaps = swaps;
    rules.swap_count = swap_count;
    return clone_row(shape_hash, block, record_off, list_name, from_key, to_key, rules);
}

bool PsoTableEditor::replace_row(uint32_t shape_hash, int block, uint64_t record_off,
                                 uint32_t list_name, uint64_t key,
                                 const PsoEditRules& rules)
{
    if (failed_)
        return false;
    PsoListView view{};
    if (!list_view(shape_hash, block, record_off, list_name, view))
        return false;
    if (view.empty || view.elem_shape == 0u || view.stride < 8u) {
        fail("replace_row: list must be non-empty shaped records");
        return false;
    }

    const PsoShape* elem_shape = find_shape(view.elem_shape);
    if (elem_shape == nullptr) {
        fail("replace_row: element shape missing");
        return false;
    }

    uint32_t idx = 0u;
    if (!find_key(shape_hash, block, record_off, list_name, key, &idx)) {
        if (!failed_)
            fail("replace_row: target key not found");
        return false;
    }

    const uint64_t row_off = view.elem_off + static_cast<uint64_t>(idx) * view.stride;
    std::vector<uint8_t> row_bytes(view.stride);
    if (!read_now(view.elem_block, row_off, row_bytes.data(), row_bytes.size()))
        return false;

    current_record_prices_.clear();
    if (!copy_inside(*elem_shape, row_bytes.data(), &rules, 0))
        return false;

    for (uint32_t off = 0u; off < view.stride; off += 16u) {
        const uint8_t chunk = static_cast<uint8_t>(std::min<uint32_t>(16u, view.stride - off));
        change(view.elem_block, row_off + off, row_bytes.data() + off, chunk);
        if (failed_)
            return false;
    }
    return true;
}

bool PsoTableEditor::insert_sorted_u32(uint32_t shape_hash, int block, uint64_t record_off,
                                       uint32_t list_name, uint32_t value)
{
    if (failed_)
        return false;
    PsoListView view{};
    if (!list_view(shape_hash, block, record_off, list_name, view))
        return false;
    if (view.empty || view.stride != 4u) {
        fail("insert_sorted_u32: expected non-empty u32 list");
        return false;
    }

    uint32_t lo = 0u;
    uint32_t hi = view.count;
    while (lo < hi) {
        const uint32_t mid = lo + (hi - lo) / 2u;
        uint8_t buf[4]{};
        if (!read_now(view.elem_block, view.elem_off + static_cast<uint64_t>(mid) * 4u, buf, 4u))
            return false;
        const uint32_t v = load_u32(buf);
        if (v < value)
            lo = mid + 1u;
        else
            hi = mid;
    }
    if (lo < view.count) {
        uint8_t buf[4]{};
        if (!read_now(view.elem_block, view.elem_off + static_cast<uint64_t>(lo) * 4u, buf, 4u))
            return false;
        if (load_u32(buf) == value) {
            ++skipped_duplicates_;
            return false;
        }
    }

    uint8_t val_bytes[4]{};
    store_u32(val_bytes, value);
    insert(shape_hash, block, record_off, list_name, lo, val_bytes, 1u);
    return !failed_;
}

bool PsoTableEditor::insert_sorted_record_u32(uint32_t shape_hash, int block, uint64_t record_off,
                                              uint32_t list_name, uint32_t key,
                                              const void* record_bytes, uint32_t record_size)
{
    if (failed_)
        return false;
    PsoListView view{};
    if (!list_view(shape_hash, block, record_off, list_name, view))
        return false;
    if (view.empty || view.stride != record_size || record_size < 4u) {
        fail("insert_sorted_record_u32: list stride mismatch");
        return false;
    }

    uint32_t lo = 0u;
    uint32_t hi = view.count;
    while (lo < hi) {
        const uint32_t mid = lo + (hi - lo) / 2u;
        uint8_t buf[4]{};
        if (!read_now(view.elem_block,
                      view.elem_off + static_cast<uint64_t>(mid) * view.stride, buf, 4u)) {
            return false;
        }
        const uint32_t v = load_u32(buf);
        if (v < key)
            lo = mid + 1u;
        else
            hi = mid;
    }
    if (lo < view.count) {
        uint8_t buf[4]{};
        if (!read_now(view.elem_block,
                      view.elem_off + static_cast<uint64_t>(lo) * view.stride, buf, 4u)) {
            return false;
        }
        if (load_u32(buf) == key) {
            ++skipped_duplicates_;
            return false;
        }
    }

    insert(shape_hash, block, record_off, list_name, lo, record_bytes, 1u);
    return !failed_;
}

PsoStatus PsoTableEditor::commit(PsoAlloc alloc, void* user,
                                 PsoCommit& out, PsoFailure& fail_out)
{
    out = PsoCommit{};
    fail_out = PsoFailure{};

    if (failed_) {
        fail_out.status = PsoStatus::rejected;
        copy_cstr_truncated(fail_out.reason, sizeof(fail_out.reason), failure_reason_);
        clear_scratch();
        return PsoStatus::rejected;
    }

    if (grown_.empty()) {
        if (skipped_duplicates_ > 0u) {
            fail_out.status = PsoStatus::skipped;
            copy_cstr_truncated(fail_out.reason, sizeof(fail_out.reason), "already present");
            clear_scratch();
            return PsoStatus::skipped;
        }
        fail_out.status = PsoStatus::rejected;
        copy_cstr_truncated(fail_out.reason, sizeof(fail_out.reason), "nothing to add");
        clear_scratch();
        return PsoStatus::rejected;
    }

    if (alloc == nullptr) {
        fail_out.status = PsoStatus::nomemory;
        copy_cstr_truncated(fail_out.reason, sizeof(fail_out.reason), "null lifetime allocator");
        clear_scratch();
        return PsoStatus::nomemory;
    }

    const uint32_t total_blocks = static_cast<uint32_t>(table_.block_count) +
                                  static_cast<uint32_t>(grown_.size());
    if (total_blocks > kPsoMaxBlockCount) {
        fail_out.status = PsoStatus::rejected;
        copy_cstr_truncated(fail_out.reason, sizeof(fail_out.reason),
                            "total block count exceeds 65535");
        clear_scratch();
        return PsoStatus::rejected;
    }

    const std::size_t block_bytes = align64(static_cast<std::size_t>(total_blocks) * sizeof(PsoBlock));
    std::size_t payload_bytes = 0u;
    for (const auto& g : grown_) {
        // Matches (size + 79) & ~63: 64-byte alignment with 16-byte safety guard.
        const std::size_t padded = (g.data.size() + 79u) & ~static_cast<std::size_t>(63u);
        if (padded > std::numeric_limits<std::size_t>::max() - payload_bytes) {
            fail_out.status = PsoStatus::nomemory;
            copy_cstr_truncated(fail_out.reason, sizeof(fail_out.reason), "allocation size overflow");
            clear_scratch();
            return PsoStatus::nomemory;
        }
        payload_bytes += padded;
    }
    const std::size_t undo_bytes = changes_.size() * sizeof(PsoCommit::Undo);
    if (block_bytes > std::numeric_limits<std::size_t>::max() - payload_bytes ||
        undo_bytes > std::numeric_limits<std::size_t>::max() - (block_bytes + payload_bytes)) {
        fail_out.status = PsoStatus::nomemory;
        copy_cstr_truncated(fail_out.reason, sizeof(fail_out.reason), "allocation size overflow");
        clear_scratch();
        return PsoStatus::nomemory;
    }
    const std::size_t total_bytes = block_bytes + payload_bytes + undo_bytes;

    void* raw_keep = alloc(total_bytes, user);
    if (raw_keep == nullptr) {
        fail_out.status = PsoStatus::nomemory;
        copy_cstr_truncated(fail_out.reason, sizeof(fail_out.reason), "lifetime allocation failed");
        clear_scratch();
        return PsoStatus::nomemory;
    }

    auto* keep = static_cast<uint8_t*>(raw_keep);
    std::memset(keep, 0, total_bytes);

    auto* published = reinterpret_cast<PsoBlock*>(keep);
    std::memcpy(published, table_.blocks,
                static_cast<std::size_t>(table_.block_count) * sizeof(PsoBlock));

    std::vector<uint8_t*> grown_ptrs(grown_.size(), nullptr);
    std::size_t cursor = block_bytes;
    for (std::size_t i = 0u; i < grown_.size(); ++i) {
        const auto& g = grown_[i];
        uint8_t* payload_dst = keep + cursor;
        if (!g.data.empty())
            std::memcpy(payload_dst, g.data.data(), g.data.size());
        PsoBlock nb{};
        nb.kind = g.kind;
        nb.size = static_cast<uint32_t>(g.data.size());
        nb.at = payload_dst;
        published[table_.block_count + i] = nb;
        grown_ptrs[i] = payload_dst;
        cursor += (g.data.size() + 79u) & ~static_cast<std::size_t>(63u);
    }

    PsoCommit::Undo* undo_ptr = nullptr;
    if (!changes_.empty()) {
        undo_ptr = reinterpret_cast<PsoCommit::Undo*>(keep + block_bytes + payload_bytes);
        for (std::size_t i = 0u; i < changes_.size(); ++i) {
            const auto& ch = changes_[i];
            undo_ptr[i].where = ch.where;
            undo_ptr[i].size = ch.size;
            std::memcpy(undo_ptr[i].bytes, ch.where, ch.size);
            std::memcpy(ch.where, ch.bytes, ch.size);
        }
    }

    out.table = &table_;
    out.game_tables = table_.game_tables;
    out.old_blocks = table_.blocks;
    out.old_count = table_.block_count;
    out.published = published;
    out.keep = keep;
    out.keep_bytes = total_bytes;
    out.undo = undo_ptr;
    out.undo_count = static_cast<int>(changes_.size());
    out.new_blocks = static_cast<int>(grown_.size());

    out.price_sites.reserve(staged_price_sites_.size());
    for (auto site : staged_price_sites_) {
        if (site.grown_index >= 0 &&
            static_cast<std::size_t>(site.grown_index) < grown_ptrs.size() &&
            site.grown_offset + 4u <= grown_[static_cast<std::size_t>(site.grown_index)].data.size()) {
            site.published_addr =
                grown_ptrs[static_cast<std::size_t>(site.grown_index)] + site.grown_offset;
            out.price_sites.push_back(site);
        }
    }

    table_.blocks = published;
    table_.block_count = static_cast<uint16_t>(total_blocks);
    if (table_.game_tables != nullptr) {
        auto* raw_tbl = static_cast<uint8_t*>(table_.game_tables);
        store_ptr(raw_tbl + kPsoGameTablesBlocksOff, published);
        store_u16(raw_tbl + kPsoGameTablesBlockCntOff, static_cast<uint16_t>(total_blocks));
    }

    fail_out.status = PsoStatus::committed;
    clear_scratch();
    return PsoStatus::committed;
}

bool validate_modshop_relative_path(std::string_view rel_path, std::string* error)
{
    return vise::mod_package::valid_relative_file(rel_path, ".modshop.json", error);
}

bool parse_modshop_json(std::string_view json,
                        ModShopMod& out_result,
                        std::string& error,
                        std::string_view fallback_id)
{
    out_result = ModShopMod{};
    ModShopMod out{};
    error.clear();

    JsonDoc doc{};
    StrictJsonParser parser(json, doc);
    if (!parser.parse(error))
        return false;

    const JsonNode& root = doc.at(doc.root);
    if (root.kind != JsonNode::Kind::object_val) {
        error = "modshop root must be a JSON object";
        return false;
    }

    bool has_schema = false;
    bool has_version = false;
    if (const JsonNode* schema = doc.find_member(doc.root, "schema"); schema != nullptr) {
        if (schema->kind != JsonNode::Kind::string_val || schema->text != "vise.modshop.v1") {
            error = "unsupported schema (expected 'vise.modshop.v1')";
            return false;
        }
        has_schema = true;
    }
    if (const JsonNode* version = doc.find_member(doc.root, "version"); version != nullptr) {
        int64_t ver = 0;
        if (!parse_strict_i64(*version, ver) || ver != 1) {
            error = "unsupported version (expected integer 1)";
            return false;
        }
        has_version = true;
    }
    if (!has_schema && !has_version) {
        error = "missing 'schema' ('vise.modshop.v1') or 'version' (1)";
        return false;
    }

    // id
    if (const JsonNode* id_node = doc.find_member(doc.root, "id"); id_node != nullptr) {
        if (id_node->kind != JsonNode::Kind::string_val) {
            error = "'id' must be a string";
            return false;
        }
        std::string id_why;
        if (!vise::mod_package::valid_package_id(id_node->text, &id_why)) {
            error = "invalid modshop id: " + id_why;
            return false;
        }
        out.id = id_node->text;
    } else if (!fallback_id.empty()) {
        out.id = std::string(fallback_id);
    } else if (has_version) {
        out.id = "modshop";
    } else {
        error = "missing required 'id'";
        return false;
    }

    // load_order
    if (const JsonNode* order = doc.find_member(doc.root, "load_order"); order != nullptr) {
        int64_t lo = 0;
        if (!parse_strict_i64(*order, lo) || lo < -1000000 || lo > 1000000) {
            error = "load_order must be an integer in -1000000..1000000";
            return false;
        }
        out.load_order = lo;
    }

    // shop
    if (const JsonNode* shop = doc.find_member(doc.root, "shop"); shop != nullptr) {
        if (!parse_strict_u32(*shop, out.shop)) {
            error = "invalid 'shop' identifier";
            return false;
        }
    }

    // tab (string or object)
    uint32_t tab_node_idx = 0u;
    if (const JsonNode* tab = doc.find_member(doc.root, "tab", &tab_node_idx); tab != nullptr) {
        if (tab->kind == JsonNode::Kind::string_val) {
            if (tab->text.empty() || tab->text.size() > 64u) {
                error = "'tab' string must be 1..64 bytes";
                return false;
            }
            out.tab_label = tab->text;
            out.tab = resolve_hash_string(tab->text);
        } else if (tab->kind == JsonNode::Kind::object_val) {
            if (const JsonNode* tid = doc.find_member(tab_node_idx, "id"); tid != nullptr) {
                if (!parse_strict_u32(*tid, out.tab)) {
                    error = "invalid tab.id";
                    return false;
                }
            }
            if (const JsonNode* tpar = doc.find_member(tab_node_idx, "parent"); tpar != nullptr) {
                if (!parse_strict_u32(*tpar, out.tab_parent)) {
                    error = "invalid tab.parent";
                    return false;
                }
            }
            if (const JsonNode* tlbl = doc.find_member(tab_node_idx, "label"); tlbl != nullptr) {
                if (tlbl->kind != JsonNode::Kind::string_val || tlbl->text.empty() ||
                    tlbl->text.size() > 64u) {
                    error = "tab.label must be a 1..64 byte string";
                    return false;
                }
                out.tab_label = tlbl->text;
            }
        } else {
            error = "'tab' must be a string or object";
            return false;
        }
    }

    // tabs[] (vise.modshop.v1 multi-tab array)
    uint32_t tabs_idx = 0u;
    if (const JsonNode* tabs = doc.find_member(doc.root, "tabs", &tabs_idx); tabs != nullptr) {
        if (tabs->kind != JsonNode::Kind::array_val) {
            error = "'tabs' must be an array";
            return false;
        }
        if (tabs->children.size() > kModShopMaxTabsPerMod) {
            error = "too many tabs (max 32)";
            return false;
        }
        std::set<std::string> seen_tabs;
        for (const uint32_t child_idx : tabs->children) {
            const JsonNode& tn = doc.at(child_idx);
            if (tn.kind != JsonNode::Kind::object_val) {
                error = "each tab entry must be an object";
                return false;
            }
            ModShopTab t{};
            const JsonNode* tid = doc.find_member(child_idx, "id");
            if (tid == nullptr || tid->kind != JsonNode::Kind::string_val ||
                tid->text.empty() || tid->text.size() > 64u) {
                error = "tab.id must be a 1..64 byte string";
                return false;
            }
            if (!seen_tabs.insert(tid->text).second) {
                error = "duplicate tab id '" + tid->text + "'";
                return false;
            }
            t.id = tid->text;
            t.tab_hash = resolve_hash_string(t.id);
            if (const JsonNode* lbl = doc.find_member(child_idx, "label"); lbl != nullptr) {
                if (lbl->kind != JsonNode::Kind::string_val || lbl->text.empty() ||
                    lbl->text.size() > 64u) {
                    error = "tab.label must be a 1..64 byte string";
                    return false;
                }
                t.label = lbl->text;
            }
            if (const JsonNode* sh = doc.find_member(child_idx, "shop"); sh != nullptr) {
                if (!parse_strict_u32(*sh, t.shop_hash)) {
                    error = "invalid tab.shop";
                    return false;
                }
            }
            if (const JsonNode* lst = doc.find_member(child_idx, "list"); lst != nullptr) {
                if (!parse_strict_u32(*lst, t.list_hash)) {
                    error = "invalid tab.list";
                    return false;
                }
            }
            if (const JsonNode* par = doc.find_member(child_idx, "parent"); par != nullptr) {
                if (!parse_strict_u32(*par, t.parent_hash)) {
                    error = "invalid tab.parent";
                    return false;
                }
            }
            out.tabs.push_back(std::move(t));
        }
        if (out.tab == 0u && !out.tabs.empty()) {
            out.tab = out.tabs.front().tab_hash;
            out.tab_label = out.tabs.front().label;
        }
    }

    // labels[]
    uint32_t labels_idx = 0u;
    if (const JsonNode* labels = doc.find_member(doc.root, "labels", &labels_idx); labels != nullptr) {
        if (labels->kind != JsonNode::Kind::array_val) {
            error = "'labels' must be an array";
            return false;
        }
        for (const uint32_t li : labels->children) {
            const JsonNode& ln = doc.at(li);
            if (ln.kind != JsonNode::Kind::object_val) {
                error = "label entry must be an object";
                return false;
            }
            const JsonNode* lid = doc.find_member(li, "id");
            const JsonNode* ltxt = doc.find_member(li, "text");
            if (lid == nullptr || lid->kind != JsonNode::Kind::string_val || lid->text.empty() ||
                ltxt == nullptr || ltxt->kind != JsonNode::Kind::string_val || ltxt->text.empty() ||
                ltxt->text.size() > 511u) {
                error = "label entry requires non-empty string 'id' and 'text' (<= 511 bytes)";
                return false;
            }
            out.labels.emplace_back(lid->text, ltxt->text);
        }
    }

    // models[]
    uint32_t models_idx = 0u;
    if (const JsonNode* models = doc.find_member(doc.root, "models", &models_idx); models != nullptr) {
        if (models->kind != JsonNode::Kind::array_val) {
            error = "'models' must be an array";
            return false;
        }
        for (const uint32_t mi : models->children) {
            const JsonNode& mn = doc.at(mi);
            uint64_t mhash = 0u;
            if (mn.kind == JsonNode::Kind::string_val) {
                if (!parse_hex_u64(mn.text, mhash)) {
                    if (mn.text.empty()) {
                        error = "empty model entry";
                        return false;
                    }
                    mhash = modshop_joaat(mn.text);
                }
            } else if (mn.kind == JsonNode::Kind::number_val) {
                int64_t v = 0;
                if (!parse_strict_i64(mn, v) || v <= 0) {
                    error = "invalid model numeric hash";
                    return false;
                }
                mhash = static_cast<uint64_t>(v);
            } else {
                error = "models entries must be strings or integers";
                return false;
            }
            out.models.push_back(mhash);
        }
    }

    // categories_with_glass / categories_without_glass
    auto parse_cat_array = [&](std::string_view key, std::vector<uint32_t>& dst) -> bool {
        uint32_t cidx = 0u;
        const JsonNode* cn = doc.find_member(doc.root, key, &cidx);
        if (cn == nullptr)
            return true;
        if (cn->kind != JsonNode::Kind::array_val) {
            error = std::string("'") + std::string(key) + "' must be an array";
            return false;
        }
        for (const uint32_t ci : cn->children) {
            uint32_t h = 0u;
            if (!parse_strict_u32(doc.at(ci), h)) {
                error = std::string("invalid hash in '") + std::string(key) + "'";
                return false;
            }
            dst.push_back(h);
        }
        return true;
    };
    if (!parse_cat_array("categories_with_glass", out.categories_with_glass) ||
        !parse_cat_array("categories_without_glass", out.categories_without_glass)) {
        return false;
    }

    // parts[] (required, 1..64)
    uint32_t parts_idx = 0u;
    const JsonNode* parts = doc.find_member(doc.root, "parts", &parts_idx);
    if (parts == nullptr || parts->kind != JsonNode::Kind::array_val) {
        error = "missing required 'parts' array";
        return false;
    }
    if (parts->children.empty()) {
        error = "'parts' array must not be empty";
        return false;
    }
    if (parts->children.size() > kModShopMaxPartsPerMod) {
        error = "'parts' exceeds cap of 64 entries";
        return false;
    }

    std::set<std::pair<std::string, std::string>> seen_id_grade;
    std::set<uint32_t> seen_items;
    std::set<uint32_t> seen_metal_ids;

    for (const uint32_t pi : parts->children) {
        const JsonNode& pn = doc.at(pi);
        if (pn.kind != JsonNode::Kind::object_val) {
            error = "each entry in 'parts' must be an object";
            return false;
        }

        ModShopPart part{};

        if (const JsonNode* n = doc.find_member(pi, "id"); n != nullptr) {
            if (n->kind != JsonNode::Kind::string_val || n->text.empty() || n->text.size() > 64u) {
                error = "part.id must be a 1..64 byte string";
                return false;
            }
            part.id = n->text;
        }
        if (const JsonNode* n = doc.find_member(pi, "grade"); n != nullptr) {
            if (n->kind != JsonNode::Kind::string_val || n->text.empty() || n->text.size() > 64u) {
                error = "part.grade must be a 1..64 byte string";
                return false;
            }
            part.grade = n->text;
        }
        if (const JsonNode* n = doc.find_member(pi, "tab"); n != nullptr) {
            if (n->kind != JsonNode::Kind::string_val || n->text.empty()) {
                error = "part.tab must be a non-empty string";
                return false;
            }
            if (!out.tabs.empty()) {
                const bool found = std::any_of(out.tabs.begin(), out.tabs.end(),
                                               [&](const ModShopTab& t) { return t.id == n->text; });
                if (!found) {
                    error = "part.tab '" + n->text + "' does not match any declared tab";
                    return false;
                }
            }
            part.tab_id = n->text;
        }
        if (const JsonNode* n = doc.find_member(pi, "label"); n != nullptr) {
            if (n->kind != JsonNode::Kind::string_val || n->text.size() > 255u) {
                error = "part.label must be a string <= 255 bytes";
                return false;
            }
            part.label = n->text;
        }

        if (const JsonNode* n = doc.find_member(pi, "item"); n != nullptr) {
            if (!parse_strict_u32(*n, part.item)) {
                error = "invalid part.item";
                return false;
            }
            if (part.id.empty() && n->kind == JsonNode::Kind::string_val)
                part.id = n->text;
        } else if (const JsonNode* n2 = doc.find_member(pi, "template_item"); n2 != nullptr) {
            if (!parse_strict_u32(*n2, part.item)) {
                error = "invalid part.template_item";
                return false;
            }
        }

        if (const JsonNode* n = doc.find_member(pi, "part"); n != nullptr) {
            if (!parse_strict_u32(*n, part.part)) {
                error = "invalid part.part";
                return false;
            }
        } else if (const JsonNode* n2 = doc.find_member(pi, "template_part"); n2 != nullptr) {
            if (!parse_strict_u32(*n2, part.part)) {
                error = "invalid part.template_part";
                return false;
            }
        }

        if (const JsonNode* n = doc.find_member(pi, "slot"); n != nullptr) {
            if (!parse_strict_u32(*n, part.slot)) {
                error = "invalid part.slot";
                return false;
            }
        }
        if (const JsonNode* n = doc.find_member(pi, "list"); n != nullptr) {
            if (!parse_strict_u32(*n, part.list)) {
                error = "invalid part.list";
                return false;
            }
        }
        if (const JsonNode* n = doc.find_member(pi, "category"); n != nullptr) {
            if (!parse_strict_u32(*n, part.category)) {
                error = "invalid part.category";
                return false;
            }
        }
        if (const JsonNode* n = doc.find_member(pi, "fits"); n != nullptr) {
            if (!parse_strict_u32(*n, part.fits)) {
                error = "invalid part.fits";
                return false;
            }
        }
        if (const JsonNode* n = doc.find_member(pi, "name"); n != nullptr) {
            if (!parse_strict_u32(*n, part.name_label)) {
                error = "invalid part.name";
                return false;
            }
        }
        if (const JsonNode* n = doc.find_member(pi, "about"); n != nullptr) {
            if (!parse_strict_u32(*n, part.about_label)) {
                error = "invalid part.about";
                return false;
            }
        }

        if (part.id.empty() && part.item == 0u && part.part == 0u) {
            error = "part entry requires 'id' or 'item'";
            return false;
        }
        if (!part.id.empty()) {
            const auto key = std::make_pair(part.id, part.grade);
            if (!seen_id_grade.insert(key).second) {
                error = "duplicate part id/grade '" + part.id + "'";
                return false;
            }
            if (part.item == 0u) {
                std::string synth = part.id;
                if (!part.grade.empty()) {
                    synth.push_back(':');
                    synth += part.grade;
                }
                part.item = modshop_joaat(synth);
            }
        }
        if (part.item != 0u && !seen_items.insert(part.item).second) {
            error = "duplicate part item hash inside manifest";
            return false;
        }

        // price: optional integer in [0, 100000000]
        if (const JsonNode* n = doc.find_member(pi, "price"); n != nullptr) {
            int64_t p = 0;
            if (!parse_strict_i64(*n, p) || p < 0 || p > static_cast<int64_t>(kModShopMaxPrice)) {
                error = "part.price must be an integer in 0..100000000";
                return false;
            }
            part.price = static_cast<uint32_t>(p);
            part.has_price = true;
        }

        // strength: optional finite number in (0, 10]
        if (const JsonNode* n = doc.find_member(pi, "strength"); n != nullptr) {
            double s = 0.0;
            if (!parse_strict_finite_double(*n, s) || s <= 0.0 || s > 10.0) {
                error = "part.strength must be a finite number in (0, 10]";
                return false;
            }
            part.strength = static_cast<float>(s);
            part.has_strength = true;
        }

        // share: optional finite number in (0, 1]
        if (const JsonNode* n = doc.find_member(pi, "share"); n != nullptr) {
            double sh = 0.0;
            if (!parse_strict_finite_double(*n, sh) || sh <= 0.0 || sh > 1.0) {
                error = "part.share must be a finite number in (0, 1]";
                return false;
            }
            part.share = static_cast<float>(sh);
            part.has_share = true;
        }

        // coverage: optional finite number in [0, 1]
        if (const JsonNode* n = doc.find_member(pi, "coverage"); n != nullptr) {
            double cov = 0.0;
            if (!parse_strict_finite_double(*n, cov) || cov < 0.0 || cov > 1.0) {
                error = "part.coverage must be a finite number in [0, 1]";
                return false;
            }
            part.coverage = static_cast<float>(cov);
        }

        // dent_scale: optional finite number in [0, 4]
        if (const JsonNode* n = doc.find_member(pi, "dent_scale"); n != nullptr) {
            double ds = 0.0;
            if (!parse_strict_finite_double(*n, ds) || ds < 0.0 || ds > 4.0) {
                error = "part.dent_scale must be a finite number in [0, 4]";
                return false;
            }
            part.dent_scale = static_cast<float>(ds);
        }

        if (const JsonNode* n = doc.find_member(pi, "stock"); n != nullptr) {
            if (n->kind != JsonNode::Kind::bool_val) {
                error = "part.stock must be a boolean";
                return false;
            }
            part.stock_part = n->bool_data;
        }
        if (const JsonNode* n = doc.find_member(pi, "replace"); n != nullptr) {
            if (n->kind != JsonNode::Kind::bool_val) {
                error = "part.replace must be a boolean";
                return false;
            }
            part.replace_existing = n->bool_data;
        }
        if (const JsonNode* n = doc.find_member(pi, "list_pattern"); n != nullptr) {
            if (n->kind != JsonNode::Kind::string_val) {
                error = "part.list_pattern must be a string";
                return false;
            }
            if (iequals_ascii(n->text, "glass_list"))
                part.clone_from_glass_list = true;
        }
        if (const JsonNode* n = doc.find_member(pi, "offer_group"); n != nullptr) {
            if (!parse_strict_u32(*n, part.offer_group)) {
                error = "invalid part.offer_group";
                return false;
            }
        }
        if (const JsonNode* n = doc.find_member(pi, "offer_anchor"); n != nullptr) {
            if (!parse_strict_u32(*n, part.offer_anchor)) {
                error = "invalid part.offer_anchor";
                return false;
            }
        }
        if (const JsonNode* n = doc.find_member(pi, "offer_after"); n != nullptr) {
            int64_t a = 0;
            if (!parse_strict_i64(*n, a) || a < 0 || a > 1) {
                error = "part.offer_after must be 0 or 1";
                return false;
            }
            part.offer_after = static_cast<uint32_t>(a);
        }

        auto parse_model_list = [&](std::string_view key, std::vector<uint32_t>& dst) -> bool {
            uint32_t midx = 0u;
            const JsonNode* mn = doc.find_member(pi, key, &midx);
            if (mn == nullptr)
                return true;
            if (mn->kind != JsonNode::Kind::array_val) {
                error = std::string("part.") + std::string(key) + " must be an array";
                return false;
            }
            if (mn->children.size() > kModShopMaxModelsPerPart) {
                error = std::string("part.") + std::string(key) + " exceeds 32 entries";
                return false;
            }
            for (const uint32_t ci : mn->children) {
                const JsonNode& cn = doc.at(ci);
                if (cn.kind == JsonNode::Kind::string_val &&
                    (cn.text.empty() || cn.text.size() > 64u)) {
                    error = "model name must be 1..64 bytes";
                    return false;
                }
                uint32_t h = 0u;
                if (!parse_strict_u32(cn, h)) {
                    error = "invalid model hash in " + std::string(key);
                    return false;
                }
                dst.push_back(h);
            }
            return true;
        };
        if (!parse_model_list("allow_models", part.allow_models) ||
            !parse_model_list("deny_models", part.deny_models)) {
            return false;
        }

        // metals[]
        uint32_t metals_idx = 0u;
        if (const JsonNode* metals = doc.find_member(pi, "metals", &metals_idx); metals != nullptr) {
            if (metals->kind != JsonNode::Kind::array_val) {
                error = "part.metals must be an array";
                return false;
            }
            for (const uint32_t mi : metals->children) {
                const JsonNode& mn = doc.at(mi);
                if (mn.kind != JsonNode::Kind::object_val) {
                    error = "metal entry must be an object";
                    return false;
                }
                ModShopMetalBox box{};
                box.part = part.part;
                const JsonNode* mid = doc.find_member(mi, "id");
                if (mid == nullptr || !parse_strict_u32(*mid, box.id)) {
                    error = "metal entry requires valid 'id'";
                    return false;
                }
                if (!seen_metal_ids.insert(box.id).second) {
                    error = "duplicate metal box id in manifest";
                    return false;
                }
                if (const JsonNode* pl = doc.find_member(mi, "place"); pl != nullptr) {
                    if (pl->kind == JsonNode::Kind::string_val) {
                        if (iequals_ascii(pl->text, "front"))
                            box.place = 1u;
                        else if (iequals_ascii(pl->text, "rear"))
                            box.place = 2u;
                        else if (iequals_ascii(pl->text, "aabb") || iequals_ascii(pl->text, "custom"))
                            box.place = 0u;
                        else {
                            error = "invalid metal.place string";
                            return false;
                        }
                    } else {
                        int64_t pv = 0;
                        if (!parse_strict_i64(*pl, pv) || pv < 0 || pv > 2) {
                            error = "metal.place integer must be 0..2";
                            return false;
                        }
                        box.place = static_cast<uint8_t>(pv);
                    }
                }
                if (const JsonNode* st = doc.find_member(mi, "strength"); st != nullptr) {
                    double sv = 0.0;
                    if (!parse_strict_finite_double(*st, sv) || sv <= 0.0 || sv > 10.0) {
                        error = "metal.strength must be in (0, 10]";
                        return false;
                    }
                    box.strength = static_cast<float>(sv);
                }
                if (const JsonNode* sh = doc.find_member(mi, "share"); sh != nullptr) {
                    double shv = 0.0;
                    if (!parse_strict_finite_double(*sh, shv) || shv <= 0.0 || shv > 1.0) {
                        error = "metal.share must be in (0, 1]";
                        return false;
                    }
                    box.share = static_cast<float>(shv);
                }
                auto parse_vec3 = [&](std::string_view k, float (&dst)[3]) -> bool {
                    uint32_t vidx = 0u;
                    const JsonNode* vn = doc.find_member(mi, k, &vidx);
                    if (vn == nullptr)
                        return true;
                    if (vn->kind != JsonNode::Kind::array_val || vn->children.size() != 3u) {
                        error = std::string("metal.") + std::string(k) + " must be a 3-number array";
                        return false;
                    }
                    for (std::size_t c = 0u; c < 3u; ++c) {
                        double fv = 0.0;
                        if (!parse_strict_finite_double(doc.at(vn->children[c]), fv)) {
                            error = "non-finite metal box coordinate";
                            return false;
                        }
                        dst[c] = static_cast<float>(fv);
                    }
                    return true;
                };
                if (!parse_vec3("low", box.low) || !parse_vec3("high", box.high))
                    return false;
                out.boxes.push_back(box);
            }
        }

        out.parts.push_back(std::move(part));
    }

    out_result = std::move(out);
    return true;
}

ModShopRegistry::ModShopRegistry() noexcept
{
    api_table_.size = static_cast<uint32_t>(sizeof(vise_modshop_api_v1));
    api_table_.version = VISE_MODSHOP_API_VERSION;
    api_table_.ctx = this;
    api_table_.is_available = &ModShopRegistry::api_is_available;
    api_table_.status = &ModShopRegistry::api_status;
    api_table_.list_registered = &ModShopRegistry::api_list_registered;
    api_table_.list_shop_items = &ModShopRegistry::api_list_shop_items;
    api_table_.get_part_status = &ModShopRegistry::api_get_part_status;
    api_table_.apply_declarative = &ModShopRegistry::api_apply_declarative;
    api_table_.register_part = &ModShopRegistry::api_register_part;
    api_table_.remove_part = &ModShopRegistry::api_remove_part;
    api_table_.clear_owner = &ModShopRegistry::api_clear_owner;
    api_table_.stats = &ModShopRegistry::api_stats;
    api_table_.set_price = &ModShopRegistry::api_set_price;
    api_table_.get_price = &ModShopRegistry::api_get_price;
    api_table_.has_part = &ModShopRegistry::api_has_part;
}

ModShopRegistry::~ModShopRegistry() noexcept
{
    uninstall_hooks_keep_trampoline();
}

void ModShopRegistry::set_min_vehicle_block_count(uint16_t min_blocks) noexcept
{
    std::lock_guard<std::recursive_mutex> lock(mutex_);
    min_vehicle_blocks_ = min_blocks;
}

const vise_modshop_api_v1* ModShopRegistry::api() noexcept
{
    return &api_table_;
}

bool ModShopRegistry::add(ModShopMod mod, std::string& error)
{
    error.clear();
    if (mod.id.empty()) {
        error = "modshop mod id is empty";
        return false;
    }

    std::lock_guard<std::recursive_mutex> lock(mutex_);
    if (hooks_installed_.load(std::memory_order_acquire)) {
        error = "cannot add declarative modshop rows after startup hooks are installed";
        return false;
    }

    for (const auto& existing : mods_) {
        if (existing.id == mod.id) {
            error = "duplicate modshop mod id '" + mod.id + "'";
            return false;
        }
    }

    std::set<uint32_t> seen_items;
    for (const auto& p : mod.parts) {
        if (p.item != 0u && !seen_items.insert(p.item).second) {
            error = "duplicate item hash inside mod '" + mod.id + "'";
            return false;
        }
    }

    for (const auto& p : mod.parts) {
        RegisteredPart rp{};
        rp.id = !p.id.empty() ? p.id : (mod.id + ":" + std::to_string(p.item));
        if (!p.grade.empty() && rp.id.find(':') == std::string::npos) {
            rp.id.push_back(':');
            rp.id += p.grade;
        }
        rp.mod_id = mod.id;
        rp.label = p.label;
        rp.owner_tag = 0u;
        rp.item_hash = p.item;
        rp.part_hash = p.part;
        rp.slot_hash = p.slot;
        rp.shop_hash = mod.shop;
        rp.list_hash = p.list;
        rp.price = p.price;
        rp.has_price = p.has_price;
        rp.strength = p.strength;
        rp.has_strength = p.has_strength;
        rp.dent_scale = p.dent_scale;
        rp.coverage = p.coverage;
        rp.installed = false;
        rp.reason = "pending";
        parts_.push_back(std::move(rp));
    }

    mods_.push_back(std::move(mod));
    std::stable_sort(mods_.begin(), mods_.end(), [](const ModShopMod& a, const ModShopMod& b) {
        if (a.load_order != b.load_order)
            return a.load_order < b.load_order;
        if (a.id != b.id)
            return a.id < b.id;
        return a.source_path < b.source_path;
    });
    return true;
}

bool ModShopRegistry::add_json(std::string_view json,
                               std::string& error,
                               std::string_view fallback_id,
                               std::int64_t load_order)
{
    ModShopMod mod{};
    if (!parse_modshop_json(json, mod, error, fallback_id))
        return false;
    if (load_order != 0 && mod.load_order == 0)
        mod.load_order = load_order;
    return add(std::move(mod), error);
}

ModShopScanReport ModShopRegistry::scan_and_load(const std::filesystem::path& root_dir,
                                                 const std::filesystem::path& packages_dir)
{
    ModShopScanReport report{};
    std::set<std::string> seen_ids;

    struct DiscoveredFile {
        std::filesystem::path path;
        std::string fallback_id;
        std::int64_t load_order = 0;
        bool from_package = false;
    };
    std::vector<DiscoveredFile> discovered;

    // 1. Active packages (packages/<id>/vise.mod.json "modshop" list or
    //    fallback packages/<id>/modshop/*.modshop.json).
    const auto pkg_scan = vise::mod_package::scan_packages(packages_dir);
    for (const auto& entry : pkg_scan.active) {
        if (!entry.valid || entry.disabled)
            continue;
        if (!entry.manifest.modshop.empty()) {
            for (const auto& rel : entry.manifest.modshop) {
                discovered.push_back(DiscoveredFile{
                    entry.root / vise::mod_package::detail::path_from_utf8(rel),
                    entry.id,
                    entry.manifest.load_order,
                    true,
                });
            }
        } else {
            const auto modshop_dir = vise::mod_package::package_subdir_if_valid(entry, "modshop");
            if (!modshop_dir.empty()) {
                std::error_code ec;
                std::vector<std::filesystem::path> pkg_files;
                for (std::filesystem::directory_iterator it(modshop_dir, ec), end;
                     !ec && it != end; it.increment(ec)) {
                    const auto p = it->path();
                    if (vise::mod_package::is_link_or_reparse_point(p))
                        continue;
                    const auto name = vise::mod_package::detail::path_to_utf8(p.filename());
                    if (ends_with_ci(name, ".modshop.json"))
                        pkg_files.push_back(p);
                }
                std::sort(pkg_files.begin(), pkg_files.end());
                for (const auto& p : pkg_files) {
                    discovered.push_back(DiscoveredFile{p, entry.id, entry.manifest.load_order, true});
                }
            }
        }
    }

    // 2. Loose mods/modshop/*.modshop.json (non-recursive, cap 64 files).
    const auto loose_dir = vise::mod_package::loose_folder(root_dir, "modshop");
    if (!vise::mod_package::is_link_or_reparse_point(loose_dir) &&
        vise::mod_package::directory_exists(loose_dir)) {
        std::error_code ec;
        std::vector<std::filesystem::path> loose_files;
        for (std::filesystem::directory_iterator it(loose_dir, ec), end;
             !ec && it != end; it.increment(ec)) {
            const auto p = it->path();
            if (vise::mod_package::is_link_or_reparse_point(p))
                continue;
            const auto name = vise::mod_package::detail::path_to_utf8(p.filename());
            if (!name.empty() && name.front() == '.')
                continue;
            if (!ends_with_ci(name, ".modshop.json"))
                continue;
            loose_files.push_back(p);
        }
        std::sort(loose_files.begin(), loose_files.end());
        if (loose_files.size() > 64u)
            loose_files.resize(64u);
        for (const auto& p : loose_files) {
            std::string stem = vise::mod_package::detail::path_to_utf8(p.filename());
            if (stem.size() > 13u)
                stem.resize(stem.size() - 13u);
            discovered.push_back(DiscoveredFile{p, stem, 0, false});
        }
    }

    for (const auto& item : discovered) {
        const std::string src_utf8 = vise::mod_package::detail::path_to_utf8(item.path);
        std::string text;
        std::string err;
        if (!read_file_bounded(item.path, kModShopMaxJsonBytes, text, err)) {
            report.issues.push_back(ModShopScanIssue{src_utf8, err});
            continue;
        }
        ModShopMod mod{};
        if (!parse_modshop_json(text, mod, err, item.fallback_id)) {
            report.issues.push_back(ModShopScanIssue{src_utf8, err});
            continue;
        }
        mod.source_path = src_utf8;
        if (item.from_package && mod.load_order == 0)
            mod.load_order = item.load_order;

        if (!seen_ids.insert(mod.id).second) {
            ++report.skipped_duplicates;
            continue;
        }
        if (!add(std::move(mod), err)) {
            report.issues.push_back(ModShopScanIssue{src_utf8, err});
            continue;
        }
        ++report.loaded_mods;
    }

    return report;
}

void ModShopRegistry::clear_owner(std::string_view mod_id)
{
    std::lock_guard<std::recursive_mutex> lock(mutex_);
    mods_.erase(std::remove_if(mods_.begin(), mods_.end(),
                               [mod_id](const ModShopMod& m) { return m.id == mod_id; }),
                mods_.end());
    parts_.erase(std::remove_if(parts_.begin(), parts_.end(),
                                [mod_id](const RegisteredPart& p) { return p.mod_id == mod_id; }),
                 parts_.end());
}

uint32_t ModShopRegistry::clear_owner(uint64_t owner_tag) noexcept
{
    if (owner_tag == 0u)
        return 0u;
    std::lock_guard<std::recursive_mutex> lock(mutex_);
    uint32_t removed = 0u;
    auto it = parts_.begin();
    while (it != parts_.end()) {
        if (it->owner_tag == owner_tag) {
            it = parts_.erase(it);
            ++removed;
        } else {
            ++it;
        }
    }
    return removed;
}

void ModShopRegistry::clear_all() noexcept
{
    std::lock_guard<std::recursive_mutex> lock(mutex_);
    mods_.clear();
    parts_.clear();
    live_price_sites_.clear();
    provenance_.clear();
    replaced_keys_.clear();
    files_edited_ = 0u;
    files_skipped_ = 0u;
    files_rejected_ = 0u;
    duplicate_rows_ = 0u;
    reader_calls_ = 0u;
    edited_mask_ = 0u;
}

bool ModShopRegistry::has_work(const PsoTables& table, uint32_t* out_root_kind) const noexcept
{
    if (out_root_kind != nullptr)
        *out_root_kind = 0u;
    if (table.blocks == nullptr || table.block_count == 0u || !pso_is_ref(table.root))
        return false;

    int root_block = -1;
    uint64_t root_off = 0u;
    pso_ref_decode(table.root, root_block, root_off);
    if (root_block < 0 || root_block >= static_cast<int>(table.block_count))
        return false;

    const uint32_t rk = table.blocks[root_block].kind;
    if (out_root_kind != nullptr)
        *out_root_kind = rk;

    std::lock_guard<std::recursive_mutex> lock(mutex_);
    if (mods_.empty())
        return false;

    switch (rk) {
    case kPsoRootPrices:
    case kPsoRootUnlocks:
    case kPsoRootItems:
    case kPsoRootShop:
        return true;
    case kPsoRootVehicle: {
        if (table.block_count < min_vehicle_blocks_)
            return false;
        const bool has_parts = has_block_kind(table, kModShopPartKind) &&
                               has_block_kind(table, kModShopSlotKind) &&
                               has_block_kind(table, kModShopMetalKind);
        const bool has_kits = has_block_kind(table, kModShopKitKind);
        return has_parts || has_kits;
    }
    default:
        return false;
    }
}

bool ModShopRegistry::build_prices(const ModShopMod& mod, PsoTableEditor& ed)
{
    int root_block = -1;
    uint64_t root_off = 0u;
    pso_ref_decode(ed.table().root, root_block, root_off);
    const uint32_t root_shape = ed.block_kind(root_block);

    struct PriceCtx {
        uint32_t item_hash;
        uint32_t new_price;
        uint32_t writes;
    };

    const auto patch_price_cb = [](PsoTableEditor& editor, uint32_t shape, uint8_t* bytes,
                                   uint32_t size, void* user) {
        if (shape != kModShopCashShape || size < 8u)
            return;
        if (load_u32(bytes) != kModShopCashCurrency)
            return;
        const PsoShape* cs = editor.find_shape(kModShopCashShape);
        if (cs == nullptr)
            return;
        const PsoMember* amt = editor.find_member(*cs, kModShopCashAmountMember);
        if (amt == nullptr || amt->offset + 4u > size)
            return;
        if (load_u32(bytes + amt->offset) != kModShopGlassStockPrice)
            return;
        auto* ctx = static_cast<PriceCtx*>(user);
        store_u32(bytes + amt->offset, ctx->new_price);
        editor.record_price_offset_in_current(ctx->item_hash, amt->offset);
        ++ctx->writes;
    };

    for (const auto& part : mod.parts) {
        if (part.item == 0u || !part.has_price)
            continue;

        if (part.item == kModShopGlassItem || part.replace_existing) {
            PriceCtx pctx{part.item, part.price, 0u};
            PsoEditRules rules{};
            rules.each = patch_price_cb;
            rules.user = &pctx;
            if (!ed.replace_row(root_shape, root_block, root_off, kModShopPriceLists[1],
                                part.item, rules)) {
                return false;
            }
            if (pctx.writes == 0u) {
                ed.fail("prices: glass row price field (2500) not found");
                return false;
            }
        } else {
            const PsoSwap swap{kModShopGlassItem, part.item};
            uint32_t part_writes = 0u;
            bool any_cloned = false;
            for (const uint32_t list_hash : kModShopPriceLists) {
                PriceCtx pctx{part.item, part.price, 0u};
                PsoEditRules rules{};
                rules.swaps = &swap;
                rules.swap_count = 1;
                rules.each = patch_price_cb;
                rules.user = &pctx;
                const bool cloned = ed.clone_row(root_shape, root_block, root_off, list_hash,
                                                 kModShopGlassItem, part.item, rules);
                if (ed.failed())
                    return false;
                part_writes += pctx.writes;
                any_cloned = any_cloned || cloned;
            }
            if (any_cloned && part_writes == 0u) {
                ed.fail("prices: cloned price rows did not rewrite stock amount (2500)");
                return false;
            }
        }
    }
    return !ed.failed();
}

bool ModShopRegistry::build_unlocks(const ModShopMod& mod, PsoTableEditor& ed)
{
    // Scan every outer shape for embedded type-5 owners of kModShopUnlockOwner
    // (depth < 6, skipping member 0x100), then scan all blocks of that outer kind
    // so list-element unlock owners (e.g. catalog_awards_sp) are always found.
    auto collect_embedded = [&](const auto& self, const PsoShape& sh, uint64_t base_off,
                                int depth, std::vector<uint64_t>& offsets) -> void {
        if (depth >= 6)
            return;
        if (sh.name == kModShopUnlockOwner)
            offsets.push_back(base_off);
        if (sh.members == nullptr)
            return;
        for (uint16_t i = 0u; i < sh.count; ++i) {
            const PsoMember& m = sh.members[i];
            if (m.name == kModShopMemberSkipName || m.type != 5u)
                continue;
            const PsoShape* sub = ed.find_shape(m.extra);
            if (sub != nullptr && sub->size > 0u &&
                static_cast<uint64_t>(m.offset) + sub->size <= sh.size) {
                self(self, *sub, base_off + m.offset, depth + 1, offsets);
            }
        }
    };

    const PsoTables& tbl = ed.table();
    PsoTableEditor::RecordPlace matched{};
    int matches = 0;

    for (uint16_t si = 0u; si < tbl.shape_count; ++si) {
        const PsoShape& outer = tbl.shapes[si];
        if (outer.size == 0u)
            continue;
        std::vector<uint64_t> emb_offsets;
        collect_embedded(collect_embedded, outer, 0u, 0, emb_offsets);
        if (emb_offsets.empty())
            continue;

        for (int b = 0; b < static_cast<int>(tbl.block_count); ++b) {
            if (ed.block_kind(b) != outer.name)
                continue;
            const uint32_t bsize = ed.block_size(b);
            for (uint64_t rec_off = 0u; rec_off + outer.size <= bsize; rec_off += outer.size) {
                for (const uint64_t emb_off : emb_offsets) {
                    PsoListView lv{};
                    if (!ed.list_view(kModShopUnlockOwner, b, rec_off + emb_off,
                                      kModShopUnlockList, lv)) {
                        return false;
                    }
                    if (!lv.empty && lv.count > 0u &&
                        ed.find_key(kModShopUnlockOwner, b, rec_off + emb_off,
                                    kModShopUnlockList, kModShopGlassItem)) {
                        matched = PsoTableEditor::RecordPlace{kModShopUnlockOwner, b,
                                                              rec_off + emb_off};
                        ++matches;
                    }
                    if (ed.failed())
                        return false;
                }
            }
        }
    }

    if (matches != 1) {
        ed.fail("unlocks: expected exactly one unlock list containing GLASS_ITEM");
        return false;
    }

    for (const auto& part : mod.parts) {
        if (part.item == 0u || part.item == kModShopGlassItem)
            continue;
        const PsoSwap swap{kModShopGlassItem, part.item};
        (void)ed.clone_row(matched.shape, matched.block, matched.offset, kModShopUnlockList,
                           kModShopGlassItem, part.item, &swap, 1);
        if (ed.failed())
            return false;
    }
    return !ed.failed();
}

bool ModShopRegistry::build_items(const ModShopMod& mod, PsoTableEditor& ed)
{
    int root_block = -1;
    uint64_t root_off = 0u;
    pso_ref_decode(ed.table().root, root_block, root_off);
    const uint32_t root_shape = ed.block_kind(root_block);

    std::vector<PsoTableEditor::RecordPlace> containers;
    ed.find_places(root_shape, root_block, root_off, kModShopItemContainer, containers, 6);
    if (ed.failed())
        return false;
    if (containers.size() != 1u) {
        ed.fail("items: expected exactly one item container (0xEEE7C663)");
        return false;
    }

    const auto& container = containers.front();
    for (const auto& part : mod.parts) {
        if (part.item == 0u || part.item == kModShopGlassItem)
            continue;
        std::array<PsoSwap, 3> swaps{};
        int n = 0;
        swaps[n++] = PsoSwap{kModShopGlassItem, part.item};
        if (part.part != 0u && part.part != kModShopGlassPart)
            swaps[n++] = PsoSwap{kModShopGlassPart, part.part};
        if (part.category != 0u && part.category != kModShopGlassCategory)
            swaps[n++] = PsoSwap{kModShopGlassCategory, part.category};
        (void)ed.clone_row(container.shape, container.block, container.offset, kModShopItemRows,
                           kModShopGlassItem, part.item, swaps.data(), n);
        if (ed.failed())
            return false;
    }

    // Optional name rows on root (0x50B297C8) if present on the root shape.
    const PsoShape* rs = ed.find_shape(root_shape);
    if (rs != nullptr && ed.find_member(*rs, kModShopNameList) != nullptr) {
        for (const auto& part : mod.parts) {
            if (part.item == 0u || part.name_label == 0u)
                continue;
            if (ed.find_key(root_shape, root_block, root_off, kModShopNameList, part.item))
                continue;
            if (ed.failed())
                return false;
            const PsoSwap swaps[3] = {
                {kModShopNamedItem, part.item},
                {kModShopNameLabel, part.name_label},
                {kModShopAboutLabel, part.about_label != 0u ? part.about_label : part.name_label},
            };
            (void)ed.clone_row(root_shape, root_block, root_off, kModShopNameList,
                               kModShopNamedItem, part.item, swaps, 3);
            if (ed.failed())
                return false;
        }
    }

    // New category rows in KINDS (0x2DE9C089) + slot grants in HAS (0xE1B6DAA6).
    if (rs != nullptr && ed.find_member(*rs, kModShopKindsList) != nullptr) {
        PsoListView kinds{};
        if (ed.list_view(root_shape, root_block, root_off, kModShopKindsList, kinds) &&
            !kinds.empty && kinds.elem_shape != 0u) {
            std::set<uint32_t> added_cats;
            for (const auto& part : mod.parts) {
                if (part.category == 0u || part.category == kModShopGlassCategory || part.fits == 0u)
                    continue;
                if (!added_cats.insert(part.category).second)
                    continue;
                if (ed.find_key(root_shape, root_block, root_off, kModShopKindsList, part.category))
                    continue;
                if (ed.failed())
                    return false;
                uint32_t glass_idx = 0u;
                if (!ed.find_key(root_shape, root_block, root_off, kModShopKindsList,
                                 kModShopGlassCategory, &glass_idx)) {
                    continue;
                }
                const PsoShape* cat_shape = ed.find_shape(kinds.elem_shape);
                if (cat_shape == nullptr)
                    return false;
                // Zero-initialize new category row so no list/ref headers alias GLASS_CATEGORY.
                std::vector<uint8_t> cat_bytes(cat_shape->size, 0u);
                store_u64(cat_bytes.data(), static_cast<uint64_t>(part.category));
                const PsoMember* goes_m = ed.find_member(*cat_shape, kModShopGoesList);
                if (goes_m != nullptr) {
                    PsoListView gv{};
                    if (ed.list_view(cat_shape->name, kinds.elem_block,
                                     kinds.elem_off + static_cast<uint64_t>(glass_idx) * kinds.stride,
                                     kModShopGoesList, gv) &&
                        !gv.empty) {
                        uint8_t fits_bytes[4]{};
                        store_u32(fits_bytes, part.fits);
                        const uint64_t new_goes = ed.append(gv.elem_kind, fits_bytes, 4u);
                        if (ed.failed())
                            return false;
                        const uint64_t rel_off =
                            gv.list_type == 113u ? static_cast<uint64_t>(goes_m->offset) + 8u
                                                 : static_cast<uint64_t>(goes_m->offset);
                        if (gv.list_type == 92u) {
                            store_u32(cat_bytes.data() + rel_off, 1u);
                            store_u32(cat_bytes.data() + rel_off + 4u, 1u);
                            store_u64(cat_bytes.data() + rel_off + 8u, new_goes);
                        } else {
                            store_u64(cat_bytes.data() + rel_off, new_goes);
                            store_u16(cat_bytes.data() + rel_off + 8u, 1u);
                            store_u16(cat_bytes.data() + rel_off + 10u, 1u);
                        }
                    }
                }
                uint32_t ins_idx = 0u;
                (void)ed.find_key(root_shape, root_block, root_off, kModShopKindsList,
                                  part.category, &ins_idx);
                ed.insert(root_shape, root_block, root_off, kModShopKindsList, ins_idx,
                          cat_bytes.data(), 1u);
                if (ed.failed())
                    return false;
            }
        }
    }

    // Category filters (categories_with_glass / categories_without_glass).
    if (!mod.categories_with_glass.empty() || !mod.categories_without_glass.empty()) {
        std::set<uint32_t> with_glass(mod.categories_with_glass.begin(),
                                      mod.categories_with_glass.end());
        std::set<uint32_t> without_glass(mod.categories_without_glass.begin(),
                                         mod.categories_without_glass.end());
        bool updated_glass_goes = false;
        const PsoShape* kind_shape = ed.find_shape(kModShopKindShape);
        if (kind_shape != nullptr && kind_shape->size >= 4u) {
            for (int b = 0; b < static_cast<int>(ed.table().block_count); ++b) {
                if (ed.block_kind(b) != kModShopKindShape)
                    continue;
                const uint32_t bsize = ed.block_size(b);
                for (uint64_t off = 0u; off + kind_shape->size <= bsize; off += kind_shape->size) {
                    uint8_t id_buf[4]{};
                    if (!ed.read_now(b, off, id_buf, 4u))
                        return false;
                    const uint32_t cat_id = load_u32(id_buf);

                    if (cat_id == kModShopGlassCategory && !without_glass.empty() &&
                        !updated_glass_goes) {
                        for (const auto& part : mod.parts) {
                            if (part.part == kModShopGlassPart && part.fits != 0u) {
                                (void)ed.insert_sorted_u32(kModShopKindShape, b, off,
                                                           kModShopGoesList, part.fits);
                                if (ed.failed())
                                    return false;
                            }
                        }
                        updated_glass_goes = true;
                    }

                    const bool is_with = with_glass.count(cat_id) > 0u;
                    const bool is_without = without_glass.count(cat_id) > 0u;
                    if (!is_with && !is_without)
                        continue;

                    std::set<uint32_t> added_fits;
                    for (const auto& part : mod.parts) {
                        if (part.fits == 0u)
                            continue;
                        if (is_with && part.part == kModShopGlassPart)
                            continue;
                        if (!added_fits.insert(part.fits).second)
                            continue;
                        uint8_t has_row[12]{};
                        store_u32(has_row + 0u, part.fits);
                        store_u32(has_row + 4u, 1u);
                        store_u32(has_row + 8u, 0xFFFFFFFFu);
                        (void)ed.insert_sorted_record_u32(kModShopKindShape, b, off,
                                                          kModShopHasList, part.fits,
                                                          has_row, 12u);
                        if (ed.failed())
                            return false;
                    }
                }
            }
        }
        // Fallback when GLASS_CATEGORY lives in root KINDS under a shape other than kModShopKindShape.
        if (!updated_glass_goes && !without_glass.empty() &&
            rs != nullptr && ed.find_member(*rs, kModShopKindsList) != nullptr) {
            PsoListView kv{};
            uint32_t gidx = 0u;
            if (ed.list_view(root_shape, root_block, root_off, kModShopKindsList, kv) &&
                !kv.empty && kv.elem_shape != 0u &&
                ed.find_key(root_shape, root_block, root_off, kModShopKindsList,
                            kModShopGlassCategory, &gidx)) {
                for (const auto& part : mod.parts) {
                    if (part.part == kModShopGlassPart && part.fits != 0u) {
                        (void)ed.insert_sorted_u32(
                            kv.elem_shape, kv.elem_block,
                            kv.elem_off + static_cast<uint64_t>(gidx) * kv.stride,
                            kModShopGoesList, part.fits);
                        if (ed.failed())
                            return false;
                    }
                }
            }
        }
    }

    return !ed.failed();
}

bool ModShopRegistry::build_shop(const ModShopMod& mod, PsoTableEditor& ed)
{
    auto find_child_page = [&](uint32_t parent_shape, int parent_block, uint64_t parent_off,
                               uint32_t page_hash, int& out_block, uint64_t& out_off,
                               uint64_t* out_ref = nullptr) -> bool {
        PsoListView pages{};
        if (!ed.list_view(parent_shape, parent_block, parent_off, kModShopPagesList, pages) ||
            pages.empty || !pages.is_refs) {
            return false;
        }
        for (uint32_t i = 0u; i < pages.count; ++i) {
            uint8_t rbuf[8]{};
            if (!ed.read_now(pages.elem_block, pages.elem_off + static_cast<uint64_t>(i) * 8u,
                             rbuf, 8u)) {
                return false;
            }
            const uint64_t ref = load_u64(rbuf);
            if (!pso_is_ref(ref))
                continue;
            int cb = -1;
            uint64_t coff = 0u;
            pso_ref_decode(ref, cb, coff);
            uint8_t idbuf[4]{};
            if (!ed.read_now(cb, coff, idbuf, 4u))
                return false;
            if (load_u32(idbuf) == page_hash) {
                out_block = cb;
                out_off = coff;
                if (out_ref != nullptr)
                    *out_ref = ref;
                return true;
            }
        }
        return false;
    };

    // Scan blocks of kind 0xA0FDCBA2 for the unique record whose first_field (skipping 0x100)
    // equals mod.shop (CAR_SHOP). That record holds PAGES (0x60744126) -> 0x3CCEB8F5 -> tab_parent.
    const PsoShape* mrs = ed.find_shape(kModShopMenuRootShape);
    if (mrs != nullptr && mrs->size >= 4u) {
        const PsoMember* ff = ed.first_field(*mrs);
        if (ff == nullptr || ff->offset + 4u > mrs->size) {
            ed.fail("shop: menu root shape (0xA0FDCBA2) missing first field");
            return false;
        }

        int mr_b = -1;
        uint64_t mr_off = 0u;
        int mr_matches = 0;
        for (int b = 0; b < static_cast<int>(ed.table().block_count); ++b) {
            if (ed.block_kind(b) != kModShopMenuRootShape)
                continue;
            const uint32_t bsize = ed.block_size(b);
            for (uint64_t off = 0u; off + mrs->size <= bsize; off += mrs->size) {
                uint8_t idb[4]{};
                if (!ed.read_now(b, off + ff->offset, idb, 4u))
                    return false;
                if (load_u32(idb) == mod.shop) {
                    mr_b = b;
                    mr_off = off;
                    ++mr_matches;
                }
            }
        }
        if (mr_matches > 1) {
            ed.fail("shop: duplicate menu root records for shop id");
            return false;
        }

        if (mr_matches == 1) {
            int p0_b = -1, body_b = -1;
            uint64_t p0_off = 0u, body_off = 0u;
            if (find_child_page(kModShopMenuRootShape, mr_b, mr_off, kModShopRootPage, p0_b, p0_off) &&
                find_child_page(kModShopPageShape, p0_b, p0_off, mod.tab_parent, body_b, body_off)) {
                int existing_tab_b = -1;
                uint64_t existing_tab_off = 0u;
                const bool tab_exists =
                    mod.tab != 0u &&
                    find_child_page(kModShopPageShape, body_b, body_off, mod.tab,
                                    existing_tab_b, existing_tab_off);

                if (!tab_exists && mod.tab != 0u) {
                    int bull_par_b = -1, bull_list_b = -1, glass_par_b = -1, glass_list_b = -1;
                    uint64_t bull_par_off = 0u, bull_list_off = 0u, glass_par_off = 0u, glass_list_off = 0u;
                    uint64_t bull_list_ref = 0u, glass_list_ref = 0u;

                    if (!find_child_page(kModShopPageShape, body_b, body_off, kModShopBullParentPage,
                                         bull_par_b, bull_par_off) ||
                        !find_child_page(kModShopPageShape, bull_par_b, bull_par_off, kModShopBullList,
                                         bull_list_b, bull_list_off, &bull_list_ref) ||
                        !find_child_page(kModShopPageShape, body_b, body_off, kModShopGlassParentPage,
                                         glass_par_b, glass_par_off) ||
                        !find_child_page(kModShopPageShape, glass_par_b, glass_par_off, kModShopGlassList,
                                         glass_list_b, glass_list_off, &glass_list_ref)) {
                        ed.fail("shop: missing bodywork bull/glass template pages");
                        return false;
                    }

                    std::vector<uint64_t> new_list_refs;
                    std::set<uint32_t> seen_lists;
                    for (const auto& part : mod.parts) {
                        if (part.list == 0u || !seen_lists.insert(part.list).second)
                            continue;
                        if (part.clone_from_glass_list) {
                            const PsoSwap sw{kModShopGlassList, part.list};
                            PsoEditRules rules{};
                            rules.swaps = &sw;
                            rules.swap_count = 1;
                            const uint64_t lr = ed.copy_below(glass_list_ref, &rules, 0);
                            if (ed.failed())
                                return false;
                            new_list_refs.push_back(lr);
                        } else {
                            PsoSwap sw[2] = {
                                {kModShopBullList, part.list},
                                {kModShopBullSlot, part.slot != 0u ? part.slot : kModShopBullSlot},
                            };
                            PsoEditRules rules{};
                            rules.swaps = sw;
                            rules.swap_count = part.slot != 0u ? 2 : 1;
                            const uint64_t lr = ed.copy_below(bull_list_ref, &rules, 0);
                            if (ed.failed())
                                return false;
                            new_list_refs.push_back(lr);
                        }
                    }

                    if (!new_list_refs.empty()) {
                        const PsoShape* ps = ed.find_shape(kModShopPageShape);
                        const PsoMember* pm = ps != nullptr ? ed.find_member(*ps, kModShopPagesList) : nullptr;
                        if (ps == nullptr || pm == nullptr) {
                            ed.fail("shop: PAGE shape or PAGES member missing");
                            return false;
                        }
                        PsoListView gpv{};
                        if (!ed.list_view(kModShopPageShape, glass_par_b, glass_par_off,
                                          kModShopPagesList, gpv) ||
                            gpv.empty) {
                            ed.fail("shop: glass parent page has empty PAGES list");
                            return false;
                        }

                        std::vector<uint8_t> tab_bytes(ps->size);
                        if (!ed.read_now(glass_par_b, glass_par_off, tab_bytes.data(), tab_bytes.size()))
                            return false;
                        store_u32(tab_bytes.data(), mod.tab);

                        std::vector<uint8_t> ref_buf(new_list_refs.size() * 8u);
                        for (std::size_t i = 0u; i < new_list_refs.size(); ++i)
                            store_u64(ref_buf.data() + i * 8u, new_list_refs[i]);
                        const uint64_t children_ref = ed.append(gpv.elem_kind, ref_buf.data(), ref_buf.size());
                        if (ed.failed())
                            return false;

                        const uint64_t rel_off =
                            gpv.list_type == 113u ? static_cast<uint64_t>(pm->offset) + 8u
                                                  : static_cast<uint64_t>(pm->offset);
                        if (gpv.list_type == 92u) {
                            store_u32(tab_bytes.data() + rel_off, static_cast<uint32_t>(new_list_refs.size()));
                            store_u32(tab_bytes.data() + rel_off + 4u, static_cast<uint32_t>(new_list_refs.size()));
                            store_u64(tab_bytes.data() + rel_off + 8u, children_ref);
                        } else {
                            store_u64(tab_bytes.data() + rel_off, children_ref);
                            store_u16(tab_bytes.data() + rel_off + 8u, static_cast<uint16_t>(new_list_refs.size()));
                            store_u16(tab_bytes.data() + rel_off + 10u, static_cast<uint16_t>(new_list_refs.size()));
                        }

                        const uint64_t tab_ref = ed.append(kModShopPageShape, tab_bytes.data(), tab_bytes.size());
                        if (ed.failed())
                            return false;

                        PsoListView body_pages{};
                        if (!ed.list_view(kModShopPageShape, body_b, body_off, kModShopPagesList, body_pages))
                            return false;
                        uint8_t tab_ref_bytes[8]{};
                        store_u64(tab_ref_bytes, tab_ref);
                        ed.insert(kModShopPageShape, body_b, body_off, kModShopPagesList,
                                  body_pages.count, tab_ref_bytes, 1u);
                        if (ed.failed())
                            return false;
                    }
                }
            }
        }
    }

    // Offers record (shape 0xBE8EEB8D keyed by first_field skipping 0x100 == mod.shop),
    // list 0xA8A86A60 of {group, list} u32 pairs.
    const PsoShape* offers_shape = ed.find_shape(kModShopOffersShape);
    if (offers_shape != nullptr && offers_shape->size >= 4u) {
        const PsoMember* offers_key = ed.first_field(*offers_shape);
        if (offers_key == nullptr || offers_key->offset + 4u > offers_shape->size) {
            ed.fail("shop: offers shape (0xBE8EEB8D) missing first field");
            return false;
        }
        int offers_block = -1;
        uint64_t offers_off = 0u;
        for (int b = 0; b < static_cast<int>(ed.table().block_count) && offers_block < 0; ++b) {
            if (ed.block_kind(b) != kModShopOffersShape)
                continue;
            const uint32_t bsize = ed.block_size(b);
            for (uint64_t off = 0u; off + offers_shape->size <= bsize; off += offers_shape->size) {
                uint8_t idb[4]{};
                if (!ed.read_now(b, off + offers_key->offset, idb, 4u))
                    return false;
                if (load_u32(idb) == mod.shop) {
                    offers_block = b;
                    offers_off = off;
                    break;
                }
            }
        }

        if (offers_block >= 0) {
            std::set<uint32_t> handled_lists;
            for (const auto& part : mod.parts) {
                if (part.list == 0u || part.offer_anchor == 0u)
                    continue;
                if (!handled_lists.insert(part.list).second)
                    continue;
                const uint32_t grp =
                    part.offer_group != 0u
                        ? part.offer_group
                        : (part.clone_from_glass_list ? kModShopBesideGlassGroup : kModShopBesideBumperGroup);

                PsoListView offers{};
                if (!ed.list_view(kModShopOffersShape, offers_block, offers_off,
                                  kModShopOffersList, offers) ||
                    offers.empty || offers.stride != 8u) {
                    ed.fail("shop: offers list missing or wrong stride");
                    return false;
                }

                bool already = false;
                int anchor_idx = -1;
                for (uint32_t i = 0u; i < offers.count; ++i) {
                    uint8_t pair[8]{};
                    if (!ed.read_now(offers.elem_block,
                                     offers.elem_off + static_cast<uint64_t>(i) * 8u, pair, 8u)) {
                        return false;
                    }
                    const uint32_t g = load_u32(pair);
                    const uint32_t l = load_u32(pair + 4u);
                    if (g == grp && l == part.list) {
                        already = true;
                        break;
                    }
                    if (g == grp && l == part.offer_anchor && anchor_idx < 0)
                        anchor_idx = static_cast<int>(i);
                }
                if (already)
                    continue;
                if (anchor_idx < 0) {
                    ed.fail("shop: offer anchor pair not found");
                    return false;
                }
                uint8_t new_pair[8]{};
                store_u32(new_pair, grp);
                store_u32(new_pair + 4u, part.list);
                ed.insert(kModShopOffersShape, offers_block, offers_off, kModShopOffersList,
                          static_cast<uint32_t>(anchor_idx) + part.offer_after, new_pair, 1u);
                if (ed.failed())
                    return false;
            }
        }
    }

    return !ed.failed();
}

bool ModShopRegistry::build_parts(const ModShopMod& mod, PsoTableEditor& ed)
{
    int root_block = -1;
    uint64_t root_off = 0u;
    pso_ref_decode(ed.table().root, root_block, root_off);
    const uint32_t root_shape = ed.block_kind(root_block);

    auto find_by_id = [&](uint32_t kind, uint32_t target_id, bool optional,
                          int& out_b, uint64_t& out_off) -> bool {
        out_b = -1;
        out_off = 0u;
        const PsoShape* sh = ed.find_shape(kind);
        if (sh == nullptr || sh->size == 0u) {
            ed.fail("parts: required shape missing");
            return false;
        }
        const PsoMember* idm = ed.find_member(*sh, kModShopRecordIdMember);
        if (idm == nullptr || idm->offset + 4u > sh->size) {
            ed.fail("parts: ID member (0xE6E17F14) missing");
            return false;
        }
        int found = 0;
        for (int b = 0; b < static_cast<int>(ed.table().block_count); ++b) {
            if (ed.block_kind(b) != kind)
                continue;
            const uint32_t bsize = ed.block_size(b);
            for (uint64_t off = 0u; off + sh->size <= bsize; off += sh->size) {
                uint8_t ib[4]{};
                if (!ed.read_now(b, off + idm->offset, ib, 4u))
                    return false;
                if (load_u32(ib) == target_id) {
                    out_b = b;
                    out_off = off;
                    ++found;
                }
            }
        }
        if (found > 1) {
            ed.fail("parts: duplicate record id found in table");
            return false;
        }
        if (found == 0 && !optional) {
            ed.fail("parts: required pattern/target record not found");
            return false;
        }
        return true;
    };

    const PsoShape* part_sh = ed.find_shape(kModShopPartKind);
    const PsoShape* slot_sh = ed.find_shape(kModShopSlotKind);
    const PsoShape* metal_sh = ed.find_shape(kModShopMetalKind);
    if (part_sh == nullptr || slot_sh == nullptr || metal_sh == nullptr) {
        ed.fail("parts: PART/SLOT/METAL shape missing");
        return false;
    }

    const PsoMember* part_id_m = ed.find_member(*part_sh, kModShopRecordIdMember);
    const PsoMember* sold_in_m = ed.find_member(*part_sh, kModShopSoldInMember);
    const PsoMember* sold_as_m = ed.find_member(*part_sh, kModShopSoldAsMember);
    const PsoMember* part_slot_m = ed.find_member(*part_sh, kModShopPartSlotMember);
    const PsoMember* feat_list_m = ed.find_member(*part_sh, kModShopFeatureListMember);
    const PsoMember* slot_id_m = ed.find_member(*slot_sh, kModShopRecordIdMember);
    const PsoMember* metal_id_m = ed.find_member(*metal_sh, kModShopRecordIdMember);
    if (part_id_m == nullptr || sold_in_m == nullptr || sold_as_m == nullptr ||
        part_slot_m == nullptr || slot_id_m == nullptr || metal_id_m == nullptr) {
        ed.fail("parts: required member missing on PART/SLOT/METAL");
        return false;
    }

    std::vector<uint64_t> new_metal_refs;
    std::vector<uint64_t> new_slot_refs;
    std::vector<uint64_t> new_part_refs;

    // 1. Metal deformation boxes.
    if (!mod.boxes.empty()) {
        int pat_b = -1;
        uint64_t pat_off = 0u;
        if (!find_by_id(kModShopMetalKind, kModShopMetalPattern, false, pat_b, pat_off))
            return false;
        std::vector<uint8_t> pat_bytes(metal_sh->size);
        if (!ed.read_now(pat_b, pat_off, pat_bytes.data(), pat_bytes.size()))
            return false;

        const PsoMember* place_m = ed.find_member(*metal_sh, kModShopMetalPlaceMember);
        const PsoMember* share_m = ed.find_member(*metal_sh, kModShopMetalShareMember);
        const PsoMember* str_m = ed.find_member(*metal_sh, kModShopMetalStrengthMember);
        const PsoMember* low_m = ed.find_member(*metal_sh, kModShopBoxLowMember);
        const PsoMember* high_m = ed.find_member(*metal_sh, kModShopBoxHighMember);

        for (const auto& box : mod.boxes) {
            int ex_b = -1;
            uint64_t ex_off = 0u;
            if (!find_by_id(kModShopMetalKind, box.id, true, ex_b, ex_off))
                return false;
            if (ex_b >= 0) {
                ed.fail("parts: metal box id already exists");
                return false;
            }
            std::vector<uint8_t> mb = pat_bytes;
            store_u32(mb.data() + metal_id_m->offset, box.id);
            if (place_m != nullptr && place_m->offset + 1u <= mb.size())
                mb[place_m->offset] = box.place;
            if (share_m != nullptr && share_m->offset + 4u <= mb.size())
                store_f32(mb.data() + share_m->offset, box.share);
            if (str_m != nullptr && str_m->offset + 4u <= mb.size())
                store_f32(mb.data() + str_m->offset, box.strength);
            if (box.place == 0u) {
                if (low_m != nullptr && low_m->offset + 16u <= mb.size()) {
                    store_f32(mb.data() + low_m->offset + 0u, box.low[0]);
                    store_f32(mb.data() + low_m->offset + 4u, box.low[1]);
                    store_f32(mb.data() + low_m->offset + 8u, box.low[2]);
                    store_f32(mb.data() + low_m->offset + 12u, box.low[0]);
                }
                if (high_m != nullptr && high_m->offset + 16u <= mb.size()) {
                    store_f32(mb.data() + high_m->offset + 0u, box.high[0]);
                    store_f32(mb.data() + high_m->offset + 4u, box.high[1]);
                    store_f32(mb.data() + high_m->offset + 8u, box.high[2]);
                    store_f32(mb.data() + high_m->offset + 12u, box.high[0]);
                }
            }
            const uint64_t mref = ed.append(kModShopMetalKind, mb.data(), mb.size());
            if (ed.failed())
                return false;
            new_metal_refs.push_back(mref);
        }
    }

    // 2. Stock parts put on sale + cloned custom parts and slots.
    int bull_part_b = -1, bull_slot_b = -1;
    uint64_t bull_part_off = 0u, bull_slot_off = 0u;
    bool have_bull_patterns = false;
    std::set<uint32_t> created_slots;

    for (const auto& part : mod.parts) {
        if (part.part == 0u)
            continue;
        if (part.stock_part) {
            int pb = -1;
            uint64_t poff = 0u;
            if (!find_by_id(kModShopPartKind, part.part, false, pb, poff))
                return false;
            uint8_t si_buf[8]{};
            if (!ed.read_now(pb, poff + sold_in_m->offset, si_buf, 8u))
                return false;
            if (load_u64(si_buf) != 0u) {
                ed.fail("parts: stock part already has non-zero SOLD_IN");
                return false;
            }
            if (part.part != kModShopGlassPart) {
                uint8_t sa_buf[4]{};
                if (!ed.read_now(pb, poff + sold_as_m->offset, sa_buf, 4u))
                    return false;
                if (load_u32(sa_buf) != 0u) {
                    ed.fail("parts: stock part already has non-zero SOLD_AS");
                    return false;
                }
                uint8_t new_sa[4]{};
                store_u32(new_sa, part.item);
                ed.change(pb, poff + sold_as_m->offset, new_sa, 4u);
            }
            uint8_t new_si[8]{};
            store_u64(new_si, kModShopSoldInBit);
            ed.change(pb, poff + sold_in_m->offset, new_si, 8u);
            if (ed.failed())
                return false;
            continue;
        }

        // Custom cloned part.
        int ex_part_b = -1;
        uint64_t ex_part_off = 0u;
        if (!find_by_id(kModShopPartKind, part.part, true, ex_part_b, ex_part_off))
            return false;
        if (ex_part_b >= 0)
            continue; // Already present: skip idempotently.

        if (!have_bull_patterns) {
            if (!find_by_id(kModShopPartKind, kModShopBullPart, false, bull_part_b, bull_part_off) ||
                !find_by_id(kModShopSlotKind, kModShopBullSlot, false, bull_slot_b, bull_slot_off)) {
                return false;
            }
            have_bull_patterns = true;
        }

        if (part.slot != 0u && created_slots.insert(part.slot).second) {
            int ex_slot_b = -1;
            uint64_t ex_slot_off = 0u;
            if (!find_by_id(kModShopSlotKind, part.slot, true, ex_slot_b, ex_slot_off))
                return false;
            if (ex_slot_b < 0) {
                std::vector<uint8_t> sb(slot_sh->size);
                if (!ed.read_now(bull_slot_b, bull_slot_off, sb.data(), sb.size()))
                    return false;
                store_u32(sb.data() + slot_id_m->offset, part.slot);
                const uint64_t sref = ed.append(kModShopSlotKind, sb.data(), sb.size());
                if (ed.failed())
                    return false;
                new_slot_refs.push_back(sref);
            }
        }

        std::vector<uint8_t> pb(part_sh->size);
        if (!ed.read_now(bull_part_b, bull_part_off, pb.data(), pb.size()))
            return false;
        if (!ed.copy_inside(*part_sh, pb.data(), nullptr, 0))
            return false;

        store_u32(pb.data() + part_id_m->offset, part.part);
        if (part.slot != 0u)
            store_u32(pb.data() + part_slot_m->offset, part.slot);
        store_u32(pb.data() + sold_as_m->offset, part.item);
        store_u64(pb.data() + sold_in_m->offset, kModShopSoldInBit);

        // Replace feature list with this part's metal box ids if any.
        std::vector<uint32_t> part_box_ids;
        for (const auto& box : mod.boxes) {
            if (box.part == part.part)
                part_box_ids.push_back(box.id);
        }
        if (feat_list_m != nullptr && !part_box_ids.empty()) {
            PsoListView fv{};
            if (ed.list_view(kModShopPartKind, bull_part_b, bull_part_off,
                             kModShopFeatureListMember, fv) &&
                !fv.empty && fv.stride == 4u) {
                std::vector<uint8_t> box_bytes(part_box_ids.size() * 4u);
                for (std::size_t i = 0u; i < part_box_ids.size(); ++i)
                    store_u32(box_bytes.data() + i * 4u, part_box_ids[i]);
                const uint64_t fref = ed.append(fv.elem_kind, box_bytes.data(), box_bytes.size());
                if (ed.failed())
                    return false;
                const uint64_t rel_off =
                    fv.list_type == 113u ? static_cast<uint64_t>(feat_list_m->offset) + 8u
                                         : static_cast<uint64_t>(feat_list_m->offset);
                if (fv.list_type == 92u) {
                    store_u32(pb.data() + rel_off, static_cast<uint32_t>(part_box_ids.size()));
                    store_u32(pb.data() + rel_off + 4u, static_cast<uint32_t>(part_box_ids.size()));
                    store_u64(pb.data() + rel_off + 8u, fref);
                } else {
                    store_u64(pb.data() + rel_off, fref);
                    store_u16(pb.data() + rel_off + 8u, static_cast<uint16_t>(part_box_ids.size()));
                    store_u16(pb.data() + rel_off + 10u, static_cast<uint16_t>(part_box_ids.size()));
                }
            }
        }

        const uint64_t pref = ed.append(kModShopPartKind, pb.data(), pb.size());
        if (ed.failed())
            return false;
        new_part_refs.push_back(pref);
    }

    // 3. Insert metals, slots, parts refs in exact order onto root 0xB411FA7E.
    std::vector<uint64_t> all_refs;
    all_refs.reserve(new_metal_refs.size() + new_slot_refs.size() + new_part_refs.size());
    all_refs.insert(all_refs.end(), new_metal_refs.begin(), new_metal_refs.end());
    all_refs.insert(all_refs.end(), new_slot_refs.begin(), new_slot_refs.end());
    all_refs.insert(all_refs.end(), new_part_refs.begin(), new_part_refs.end());

    if (!all_refs.empty()) {
        PsoListView ev{};
        if (!ed.list_view(root_shape, root_block, root_off, kModShopEverythingList, ev) ||
            ev.empty || !ev.is_refs) {
            ed.fail("parts: root everything list (0xB411FA7E) missing or not a ref list");
            return false;
        }
        std::vector<uint8_t> ref_bytes(all_refs.size() * 8u);
        for (std::size_t i = 0u; i < all_refs.size(); ++i)
            store_u64(ref_bytes.data() + i * 8u, all_refs[i]);
        ed.insert(root_shape, root_block, root_off, kModShopEverythingList, ev.count,
                  ref_bytes.data(), static_cast<uint32_t>(all_refs.size()));
    }

    return !ed.failed();
}

bool ModShopRegistry::build_cars(const ModShopMod& mod, PsoTableEditor& ed)
{
    if (mod.models.empty())
        return true;

    const PsoShape* kit_sh = ed.find_shape(kModShopKitKind);
    if (kit_sh == nullptr || kit_sh->size == 0u) {
        ed.fail("cars: KIT shape (0x78814510) missing");
        return false;
    }
    const PsoMember* model_m = ed.find_member(*kit_sh, kModShopKitModelMember);
    if (model_m == nullptr || model_m->offset + 8u > kit_sh->size) {
        ed.fail("cars: KIT model member (0x9629979A) missing");
        return false;
    }

    std::set<uint64_t> allow_models(mod.models.begin(), mod.models.end());
    std::vector<uint32_t> part_hashes;
    std::vector<uint32_t> slot_hashes;
    std::set<uint32_t> seen_slots;
    for (const auto& p : mod.parts) {
        if (p.part != 0u)
            part_hashes.push_back(p.part);
        if (p.slot != 0u && seen_slots.insert(p.slot).second)
            slot_hashes.push_back(p.slot);
    }

    auto add_missing_u32 = [&](int b, uint64_t off, uint32_t list_hash,
                               const std::vector<uint32_t>& hashes) -> bool {
        PsoListView lv{};
        if (!ed.list_view(kModShopKitKind, b, off, list_hash, lv))
            return false;
        if (lv.empty || lv.stride != 4u)
            return true;
        std::set<uint32_t> existing;
        for (uint32_t i = 0u; i < lv.count; ++i) {
            uint8_t buf[4]{};
            if (!ed.read_now(lv.elem_block, lv.elem_off + static_cast<uint64_t>(i) * 4u, buf, 4u))
                return false;
            existing.insert(load_u32(buf));
        }
        std::vector<uint8_t> to_append;
        for (const uint32_t h : hashes) {
            if (existing.insert(h).second) {
                uint8_t buf[4]{};
                store_u32(buf, h);
                to_append.insert(to_append.end(), buf, buf + 4u);
            }
        }
        if (!to_append.empty()) {
            ed.insert(kModShopKitKind, b, off, list_hash, lv.count, to_append.data(),
                      static_cast<uint32_t>(to_append.size() / 4u));
        }
        return !ed.failed();
    };

    uint32_t matched_kits = 0u;
    for (int b = 0; b < static_cast<int>(ed.table().block_count); ++b) {
        if (ed.block_kind(b) != kModShopKitKind)
            continue;
        const uint32_t bsize = ed.block_size(b);
        for (uint64_t off = 0u; off + kit_sh->size <= bsize; off += kit_sh->size) {
            uint8_t mb[8]{};
            if (!ed.read_now(b, off + model_m->offset, mb, 8u))
                return false;
            const uint64_t model_hash = load_u64(mb);
            if (allow_models.count(model_hash) == 0u)
                continue;

            PsoListView parts_lv{};
            if (!ed.list_view(kModShopKitKind, b, off, kModShopKitPartsList, parts_lv))
                return false;
            if (parts_lv.empty)
                continue;

            if (!add_missing_u32(b, off, kModShopKitPartsList, part_hashes))
                return false;
            if (ed.find_member(*kit_sh, kModShopKitSlotsList) != nullptr) {
                if (!add_missing_u32(b, off, kModShopKitSlotsList, slot_hashes))
                    return false;
            }
            ++matched_kits;
        }
    }

    if (matched_kits == 0u) {
        ed.fail("cars: zero kits matched declared model filter");
        return false;
    }
    return !ed.failed();
}

bool ModShopRegistry::apply_mod_to_table(const ModShopMod& mod,
                                         PsoTables& table,
                                         uint32_t root_kind,
                                         PsoAlloc alloc,
                                         void* user,
                                         bool in_place,
                                         PsoCommit& out_commit,
                                         PsoStatus& out_status,
                                         uint32_t& out_edit_bits,
                                         uint32_t& out_duplicates)
{
    out_commit = PsoCommit{};
    out_status = PsoStatus::rejected;
    out_edit_bits = 0u;
    out_duplicates = 0u;

    PsoTableEditor ed(table);
    if (ed.failed())
        return false;

    bool ok = true;
    switch (root_kind) {
    case kPsoRootPrices:
        out_edit_bits |= VISE_MODSHOP_EDIT_BIT_PRICES;
        for (const auto& p : mod.parts) {
            if (p.item == kModShopGlassItem && p.has_price && !p.replace_existing) {
                if (std::find(replaced_keys_.begin(), replaced_keys_.end(), p.item) !=
                    replaced_keys_.end()) {
                    ed.fail("prices: duplicate replace on stock row without replace=true");
                    ok = false;
                    break;
                }
            }
        }
        if (ok)
            ok = build_prices(mod, ed);
        if (ok) {
            for (const auto& p : mod.parts) {
                if ((p.item == kModShopGlassItem || p.replace_existing) && p.has_price) {
                    if (std::find(replaced_keys_.begin(), replaced_keys_.end(), p.item) ==
                        replaced_keys_.end()) {
                        replaced_keys_.push_back(p.item);
                    }
                }
            }
        }
        break;
    case kPsoRootUnlocks:
        out_edit_bits |= VISE_MODSHOP_EDIT_BIT_UNLOCKS;
        ok = build_unlocks(mod, ed);
        break;
    case kPsoRootItems:
        out_edit_bits |= VISE_MODSHOP_EDIT_BIT_ITEMS;
        ok = build_items(mod, ed);
        break;
    case kPsoRootShop:
        out_edit_bits |= VISE_MODSHOP_EDIT_BIT_SHOP;
        ok = build_shop(mod, ed);
        break;
    case kPsoRootVehicle: {
        const bool do_parts = has_block_kind(table, kModShopPartKind) &&
                              has_block_kind(table, kModShopSlotKind) &&
                              has_block_kind(table, kModShopMetalKind);
        const bool do_cars = has_block_kind(table, kModShopKitKind) && !mod.models.empty();
        if (do_parts) {
            out_edit_bits |= VISE_MODSHOP_EDIT_BIT_PARTS;
            ok = build_parts(mod, ed);
        }
        if (ok && do_cars) {
            out_edit_bits |= VISE_MODSHOP_EDIT_BIT_CARS;
            ok = build_cars(mod, ed);
        }
        break;
    }
    default:
        return false;
    }

    out_duplicates = ed.duplicate_skips();
    if (!ok) {
        PsoFailure f{};
        out_status = ed.commit(alloc, user, out_commit, f);
        return false;
    }

    PsoFailure fail_info{};
    out_status = ed.commit(alloc, user, out_commit, fail_info);
    if (out_status != PsoStatus::committed)
        return false;

    if (in_place) {
        for (const auto& site : out_commit.price_sites) {
            if (site.published_addr != nullptr) {
                live_price_sites_.push_back(LivePriceSite{
                    site.item_hash, site.published_addr, load_u32(site.published_addr)});
            }
        }
    }

    for (const auto& p : mod.parts) {
        if (p.item != 0u) {
            provenance_.push_back(ProvenanceEntry{mod.id, root_kind, p.item, p.part});
        }
    }

    for (auto& rp : parts_) {
        if (rp.mod_id == mod.id) {
            rp.installed = true;
            rp.reason.clear();
        }
    }

    return true;
}

std::vector<PsoCommit> ModShopRegistry::apply(PsoTables& table,
                                              uint32_t root_kind,
                                              PsoAlloc alloc,
                                              void* user,
                                              bool in_place)
{
    std::vector<PsoCommit> committed;
    std::lock_guard<std::recursive_mutex> lock(mutex_);
    ++reader_calls_;
    reader_seen_.store(true, std::memory_order_release);

    for (const auto& mod : mods_) {
        PsoCommit c{};
        PsoStatus st = PsoStatus::rejected;
        uint32_t bits = 0u;
        uint32_t dups = 0u;
        const bool ok =
            apply_mod_to_table(mod, table, root_kind, alloc, user, in_place, c, st, bits, dups);
        duplicate_rows_ += dups;
        if (ok) {
            ++files_edited_;
            edited_mask_ |= bits;
            committed.push_back(std::move(c));
        } else if (st == PsoStatus::skipped) {
            ++files_skipped_;
        } else {
            ++files_rejected_;
            for (auto& rp : parts_) {
                if (rp.mod_id == mod.id && !rp.installed)
                    rp.reason = "rejected";
            }
        }
    }
    return committed;
}

void ModShopRegistry::apply_labels(TextLabelsNative& labels)
{
    std::lock_guard<std::recursive_mutex> lock(mutex_);
    auto set_one = [&](uint32_t hash, const std::string& text) {
        if (hash == 0u || text.empty())
            return;
        NativeCallContext ctx{};
        ctx.push_u64(hash);
        ctx.push_ptr(text.c_str());
        (void)text_label_set_native(&labels, ctx);
    };
    for (const auto& mod : mods_) {
        if (mod.tab != 0u && !mod.tab_label.empty())
            set_one(mod.tab, mod.tab_label);
        for (const auto& t : mod.tabs) {
            if (t.tab_hash != 0u && !t.label.empty())
                set_one(t.tab_hash, t.label);
        }
        for (const auto& kv : mod.labels) {
            set_one(resolve_hash_string(kv.first), kv.second);
        }
        for (const auto& p : mod.parts) {
            if (p.name_label != 0u && !p.label.empty())
                set_one(p.name_label, p.label);
        }
    }
}

bool ModShopRegistry::set_price(uint32_t item_hash, uint32_t price) noexcept
{
    if (item_hash == 0u || price > kModShopMaxPrice)
        return false;
    std::lock_guard<std::recursive_mutex> lock(mutex_);
    bool updated = false;
    for (auto& site : live_price_sites_) {
        if (site.item_hash == item_hash && site.addr != nullptr) {
            if (load_u32(site.addr) == site.last_price) {
                std::atomic_thread_fence(std::memory_order_release);
                store_u32(site.addr, price);
                site.last_price = price;
                updated = true;
            }
        }
    }
    if (updated) {
        for (auto& rp : parts_) {
            if (rp.item_hash == item_hash) {
                rp.price = price;
                rp.has_price = true;
            }
        }
    }
    return updated;
}

bool ModShopRegistry::get_price(uint32_t item_hash, uint32_t& out_price) const noexcept
{
    if (item_hash == 0u)
        return false;
    std::lock_guard<std::recursive_mutex> lock(mutex_);
    for (auto it = live_price_sites_.rbegin(); it != live_price_sites_.rend(); ++it) {
        if (it->item_hash == item_hash) {
            out_price = it->last_price;
            return true;
        }
    }
    for (auto it = parts_.rbegin(); it != parts_.rend(); ++it) {
        if (it->item_hash == item_hash && it->has_price) {
            out_price = it->price;
            return true;
        }
    }
    return false;
}

bool ModShopRegistry::has_part(uint32_t part_hash) const noexcept
{
    if (part_hash == 0u)
        return false;
    std::lock_guard<std::recursive_mutex> lock(mutex_);
    for (const auto& p : provenance_) {
        if (p.record_kind == part_hash || p.key == part_hash)
            return true;
    }
    for (const auto& rp : parts_) {
        if (rp.part_hash == part_hash || rp.item_hash == part_hash)
            return true;
    }
    return false;
}

#if (defined(_WIN32) && (defined(_M_X64) || defined(__x86_64__))) || defined(PENGVIN_NATIVE)
uint64_t VISE_GAME_CALL ModShopRegistry::copy_detour(void** file, void* out, uint64_t flag) noexcept
{
    auto* self = g_active_modshop_registry.load(std::memory_order_acquire);
    if (self == nullptr)
        return 0u;
    self->copy_entered_.fetch_add(1u, std::memory_order_relaxed);
    auto orig = reinterpret_cast<PsoReaderFn>(self->copy_trampoline_.load(std::memory_order_acquire));
    if (orig == nullptr)
        return 0u;
    return self->handle_reader_detour(file, out, flag, false, orig);
}

uint64_t VISE_GAME_CALL ModShopRegistry::fix_detour(void** file, void* out, uint64_t flag) noexcept
{
    auto* self = g_active_modshop_registry.load(std::memory_order_acquire);
    if (self == nullptr)
        return 0u;
    auto orig = reinterpret_cast<PsoReaderFn>(self->fix_trampoline_.load(std::memory_order_acquire));
    if (orig == nullptr)
        return 0u;
    return self->handle_reader_detour(file, out, flag, true, orig);
}

uint64_t ModShopRegistry::handle_reader_detour(void** file, void* out, uint64_t flag,
                                               bool in_place, PsoReaderFn original) noexcept
{
    if (file == nullptr || *file == nullptr)
        return original(file, out, flag);

    void* const raw_table = *file;
    std::vector<PsoCommit> committed;
    PsoTables view{};

    struct ApplyCtx {
        ModShopRegistry* self;
        void* raw_table;
        PsoTables* view;
        std::vector<PsoCommit>* committed;
        bool in_place;
    };

    // Lock outside invoke_guarded so SEH unwind cannot leak the mutex.
    {
        std::lock_guard<std::recursive_mutex> lock(mutex_);
        ApplyCtx actx{this, raw_table, &view, &committed, in_place};
        const FaultReport rep = invoke_guarded(
            [](void* u) {
                auto* ctx = static_cast<ApplyCtx*>(u);
                uint32_t rk = 0u;
                if (pso_view_game_table(ctx->raw_table, *ctx->view) &&
                    ctx->self->has_work(*ctx->view, &rk)) {
                    *ctx->committed = ctx->self->apply(*ctx->view, rk, &win32_lifetime_alloc,
                                                       nullptr, ctx->in_place);
                }
            },
            &actx);
        if (rep.faulted)
            committed.clear();
    }

    const uint64_t result = original(file, out, flag);

    if (!committed.empty() && (!in_place || *file == raw_table)) {
        struct PutBackCtx {
            std::vector<PsoCommit>* committed;
            bool restore_headers;
        } pctx{&committed, !in_place};
        std::lock_guard<std::recursive_mutex> lock(mutex_);
        (void)invoke_guarded(
            [](void* u) {
                auto* ctx = static_cast<PutBackCtx*>(u);
                for (auto it = ctx->committed->rbegin(); it != ctx->committed->rend(); ++it)
                    it->put_back(ctx->restore_headers);
            },
            &pctx);
    }

    return result;
}
#endif

bool ModShopRegistry::install_hooks(void* image_base,
                                    uint32_t image_size,
                                    uint32_t coff_timestamp,
                                    std::string* out_error,
                                    bool install_even_if_empty)
{
    auto set_err = [&](std::string_view msg, std::string_view st) {
        status_reason_ = std::string(st);
        if (out_error != nullptr)
            *out_error = std::string(msg);
        return false;
    };

    std::lock_guard<std::recursive_mutex> lock(mutex_);
    if (hooks_installed_.load(std::memory_order_acquire))
        return true;

#if !((defined(_WIN32) && (defined(_M_X64) || defined(__x86_64__))) || defined(PENGVIN_NATIVE))
    (void)image_base;
    (void)image_size;
    (void)coff_timestamp;
    (void)install_even_if_empty;
    return set_err("startup PSO hooks require Windows x64", "offline");
#else
    if (image_base == nullptr || coff_timestamp != kPsoModShopCoffTimestamp ||
        image_size < kPsoModShopImageSize) {
        return set_err("game image does not match VI 1.0.2.1 profile gate", "offline");
    }

    if (mods_.empty() && !install_even_if_empty) {
        status_reason_ = "idle";
        return true;
    }

    const auto base = reinterpret_cast<std::uintptr_t>(image_base);
    void* const copy_site = reinterpret_cast<void*>(base + kPsoCopyRva);
    void* const fix_site = reinterpret_cast<void*>(base + kPsoFixRva);

    std::array<uint8_t, kPsoPrologueBytes> copy_bytes{};
    std::array<uint8_t, kPsoPrologueBytes> fix_bytes{};
    if (!read_code_guarded(copy_site, copy_bytes) || !read_code_guarded(fix_site, fix_bytes)) {
        return set_err("failed to read 64-byte prologues at PSO reader sites", "prologue_mismatch");
    }
    if (!modshop_prologue_matches(copy_bytes.data(), copy_bytes.size(), kPsoCopyPrologue) ||
        !modshop_prologue_matches(fix_bytes.data(), fix_bytes.size(), kPsoFixPrologue)) {
        return set_err("PSO reader 64-byte prologue mismatch (copy or fix)", "prologue_mismatch");
    }

    g_active_modshop_registry.store(this, std::memory_order_release);
    copy_entered_.store(0u, std::memory_order_release);

    std::string hook_err;
    const auto copy_patch_span = std::span<const uint8_t>(kPsoCopyPrologue).first(kPsoPatchLen);
    const auto fix_patch_span = std::span<const uint8_t>(kPsoFixPrologue).first(kPsoPatchLen);
#if defined(PENGVIN_NATIVE)
    static_assert(sizeof(std::atomic<void*>) == sizeof(void*) &&
                  std::atomic<void*>::is_always_lock_free);
    if (!pengvin_vise_install_detour(copy_site, copy_patch_span.data(),
                                     std::min<std::size_t>(copy_patch_span.size(), 32u),
                                     reinterpret_cast<void*>(&ModShopRegistry::copy_detour),
                                     reinterpret_cast<void**>(&copy_trampoline_))) {
        g_active_modshop_registry.store(nullptr, std::memory_order_release);
        const char* why = pengvin_vise_last_detour_refusal();
        return set_err(std::string("copy reader hook install failed: ") + (why ? why : "detour refused"),
                       "prologue_mismatch");
    }
    copy_site_ = copy_site;

    if (!pengvin_vise_install_detour(fix_site, fix_patch_span.data(),
                                     std::min<std::size_t>(fix_patch_span.size(), 32u),
                                     reinterpret_cast<void*>(&ModShopRegistry::fix_detour),
                                     reinterpret_cast<void**>(&fix_trampoline_))) {
        if (copy_entered_.load(std::memory_order_acquire) == 0u) {
            (void)pengvin_vise_remove_detour(copy_site_);
            copy_site_ = nullptr;
            copy_trampoline_.store(nullptr, std::memory_order_release);
            g_active_modshop_registry.store(nullptr, std::memory_order_release);
        }
        const char* why = pengvin_vise_last_detour_refusal();
        return set_err(std::string("fix reader hook install failed: ") + (why ? why : "detour refused"),
                       "prologue_mismatch");
    }
    fix_site_ = fix_site;
#else
    if (!copy_hook_.install(copy_site, reinterpret_cast<void*>(&ModShopRegistry::copy_detour),
                            copy_patch_span, kPsoPatchLen, &hook_err, &copy_trampoline_)) {
        g_active_modshop_registry.store(nullptr, std::memory_order_release);
        return set_err("copy reader hook install failed: " + hook_err, "prologue_mismatch");
    }

    if (!fix_hook_.install(fix_site, reinterpret_cast<void*>(&ModShopRegistry::fix_detour),
                           fix_patch_span, kPsoPatchLen, &hook_err, &fix_trampoline_)) {
        // Only uninstall copy if no game thread has entered it yet.
        if (copy_entered_.load(std::memory_order_acquire) == 0u) {
            (void)copy_hook_.uninstall();
            copy_trampoline_.store(nullptr, std::memory_order_release);
            g_active_modshop_registry.store(nullptr, std::memory_order_release);
        }
        return set_err("fix reader hook install failed: " + hook_err, "prologue_mismatch");
    }
#endif

    hooks_installed_.store(true, std::memory_order_release);
    status_reason_ = "ready";
    return true;
#endif
}

void ModShopRegistry::uninstall_hooks_keep_trampoline() noexcept
{
    std::lock_guard<std::recursive_mutex> lock(mutex_);
#if defined(PENGVIN_NATIVE)
    if (fix_site_ != nullptr) {
        (void)pengvin_vise_remove_detour(fix_site_);
        fix_site_ = nullptr;
    }
    if (copy_site_ != nullptr) {
        (void)pengvin_vise_remove_detour(copy_site_);
        copy_site_ = nullptr;
    }
#else
    if (fix_hook_.installed())
        (void)fix_hook_.uninstall_keep_trampoline();
    if (copy_hook_.installed())
        (void)copy_hook_.uninstall_keep_trampoline();
#endif
    hooks_installed_.store(false, std::memory_order_release);
#if (defined(_WIN32) && (defined(_M_X64) || defined(__x86_64__))) || defined(PENGVIN_NATIVE)
    ModShopRegistry* expected = this;
    (void)g_active_modshop_registry.compare_exchange_strong(expected, nullptr,
                                                            std::memory_order_acq_rel);
#endif
}

bool ModShopRegistry::hooks_installed() const noexcept
{
    return hooks_installed_.load(std::memory_order_acquire);
}

bool ModShopRegistry::is_available() const noexcept
{
    return hooks_installed_.load(std::memory_order_acquire);
}

const char* ModShopRegistry::status_string() const noexcept
{
    std::lock_guard<std::recursive_mutex> lock(mutex_);
    return status_reason_.c_str();
}

vise_modshop_stats_v1 ModShopRegistry::get_stats() const noexcept
{
    std::lock_guard<std::recursive_mutex> lock(mutex_);
    vise_modshop_stats_v1 st{};
    st.size = static_cast<uint32_t>(sizeof(vise_modshop_stats_v1));
    st.mods_queued = static_cast<uint32_t>(mods_.size());
    st.parts_registered = static_cast<uint32_t>(parts_.size());
    st.files_edited = files_edited_;
    st.files_skipped = files_skipped_;
    st.files_rejected = files_rejected_;
    st.duplicate_rows = duplicate_rows_;
    st.live_price_sites = static_cast<uint32_t>(live_price_sites_.size());
    st.reader_calls = reader_calls_;
    st.edited_mask = edited_mask_;
    return st;
}

void ModShopRegistry::fill_part_status(const RegisteredPart& part,
                                       bool available,
                                       vise_modshop_part_status_v1& out) noexcept
{
    const uint32_t caller_size = out.size;
    std::memset(&out, 0, sizeof(out));
    out.size = caller_size >= sizeof(out) ? static_cast<uint32_t>(sizeof(out)) : caller_size;
    out.item_hash = part.item_hash;
    out.part_hash = part.part_hash;
    out.slot_hash = part.slot_hash;
    out.shop_hash = part.shop_hash;
    out.list_hash = part.list_hash;
    out.price = part.price;
    out.has_price = part.has_price ? 1 : 0;
    out.strength = part.strength;
    out.has_strength = part.has_strength ? 1 : 0;
    out.dent_scale = part.dent_scale;
    out.coverage = part.coverage;
    out.installed = part.installed ? 1 : 0;
    out.available = available ? 1 : 0;
    out.is_runtime = part.owner_tag != 0u ? 1 : 0;
    out.owner_tag = part.owner_tag;
    copy_cstr_truncated(out.id, sizeof(out.id), part.id);
    copy_cstr_truncated(out.mod_id, sizeof(out.mod_id), part.mod_id);
    copy_cstr_truncated(out.reason, sizeof(out.reason), part.reason);
}

int32_t VISE_CALL ModShopRegistry::api_is_available(void* ctx) noexcept
{
    if (ctx == nullptr)
        return 0;
    return static_cast<ModShopRegistry*>(ctx)->is_available() ? 1 : 0;
}

vise_status_t VISE_CALL ModShopRegistry::api_status(void* ctx,
                                                    char* out_buf,
                                                    uint32_t buf_cap) noexcept
{
    if (ctx == nullptr || out_buf == nullptr || buf_cap == 0u)
        return VISE_ERR_INVALID_ARG;
    auto* self = static_cast<ModShopRegistry*>(ctx);
    std::lock_guard<std::recursive_mutex> lock(self->mutex_);
    copy_cstr_truncated(out_buf, buf_cap, self->status_reason_);
    return VISE_OK;
}

vise_status_t VISE_CALL ModShopRegistry::api_list_registered(void* ctx,
                                                             vise_modshop_part_status_v1* out,
                                                             uint32_t cap,
                                                             uint32_t* out_count) noexcept
{
    return api_list_shop_items(ctx, 0u, out, cap, out_count);
}

vise_status_t VISE_CALL ModShopRegistry::api_list_shop_items(void* ctx,
                                                             uint32_t shop_hash,
                                                             vise_modshop_part_status_v1* out,
                                                             uint32_t cap,
                                                             uint32_t* out_count) noexcept
{
    if (ctx == nullptr || out_count == nullptr)
        return VISE_ERR_INVALID_ARG;
    if (cap == 0u) {
        *out_count = 0u;
        return VISE_OK;
    }
    if (out == nullptr)
        return VISE_ERR_INVALID_ARG;
    for (uint32_t i = 0u; i < cap; ++i) {
        if (out[i].size < sizeof(vise_modshop_part_status_v1))
            return VISE_ERR_INVALID_ARG;
    }

    auto* self = static_cast<ModShopRegistry*>(ctx);
    std::lock_guard<std::recursive_mutex> lock(self->mutex_);
    const bool avail = self->is_available();
    uint32_t written = 0u;
    for (const auto& p : self->parts_) {
        if (written >= cap)
            break;
        if (shop_hash != 0u && p.shop_hash != shop_hash)
            continue;
        fill_part_status(p, avail, out[written]);
        ++written;
    }
    *out_count = written;
    return VISE_OK;
}

vise_status_t VISE_CALL ModShopRegistry::api_get_part_status(void* ctx,
                                                             const char* id,
                                                             vise_modshop_part_status_v1* out) noexcept
{
    if (ctx == nullptr || id == nullptr || out == nullptr ||
        out->size < sizeof(vise_modshop_part_status_v1)) {
        return VISE_ERR_INVALID_ARG;
    }
    auto* self = static_cast<ModShopRegistry*>(ctx);
    std::lock_guard<std::recursive_mutex> lock(self->mutex_);
    const std::string_view key(id);
    const bool avail = self->is_available();
    for (const auto& p : self->parts_) {
        if (p.id == key) {
            fill_part_status(p, avail, *out);
            return VISE_OK;
        }
    }
    std::memset(out, 0, sizeof(*out));
    out->size = static_cast<uint32_t>(sizeof(*out));
    out->available = avail ? 1 : 0;
    copy_cstr_truncated(out->id, sizeof(out->id), key);
    copy_cstr_truncated(out->reason, sizeof(out->reason), "missing");
    return VISE_ERR_NOT_FOUND;
}

vise_status_t VISE_CALL ModShopRegistry::api_apply_declarative(void* ctx,
                                                               const char* json_utf8,
                                                               uint32_t json_len,
                                                               char* out_error,
                                                               uint32_t error_cap) noexcept
{
    if (ctx == nullptr || json_utf8 == nullptr || json_len == 0u)
        return VISE_ERR_INVALID_ARG;
    auto* self = static_cast<ModShopRegistry*>(ctx);
    if (self->hooks_installed()) {
        copy_cstr_truncated(out_error, error_cap, "startup PSO hooks already installed");
        return VISE_ERR_UNAVAILABLE;
    }
    try {
        std::string err;
        if (!self->add_json(std::string_view(json_utf8, json_len), err)) {
            copy_cstr_truncated(out_error, error_cap, err);
            return VISE_ERR_INVALID_ARG;
        }
        if (out_error != nullptr && error_cap > 0u)
            out_error[0] = '\0';
        return VISE_OK;
    } catch (...) {
        copy_cstr_truncated(out_error, error_cap, "out of memory");
        return VISE_ERR_OUT_OF_MEMORY;
    }
}

vise_status_t VISE_CALL ModShopRegistry::api_register_part(void* ctx,
                                                           uint64_t owner_tag,
                                                           const vise_modshop_part_register_v1* part) noexcept
{
    if (ctx == nullptr || owner_tag == 0u || part == nullptr ||
        part->size < sizeof(vise_modshop_part_register_v1) ||
        part->id == nullptr || part->id[0] == '\0') {
        return VISE_ERR_INVALID_ARG;
    }
    auto* self = static_cast<ModShopRegistry*>(ctx);
    try {
        std::lock_guard<std::recursive_mutex> lock(self->mutex_);
        const std::string_view id(part->id);
        for (auto& existing : self->parts_) {
            if (existing.id == id) {
                if (existing.owner_tag != owner_tag)
                    return VISE_ERR_ALREADY_REGISTERED;
                existing.item_hash = part->item_hash;
                existing.part_hash = part->part_hash;
                existing.slot_hash = part->slot_hash;
                existing.shop_hash = part->shop_hash != 0u ? part->shop_hash : kModShopCarShop;
                existing.list_hash = part->list_hash;
                existing.price = part->price;
                existing.has_price = part->has_price != 0;
                existing.strength = part->strength;
                existing.has_strength = part->has_strength != 0;
                existing.coverage = part->coverage;
                existing.dent_scale = part->dent_scale;
                return VISE_OK;
            }
        }
        RegisteredPart rp{};
        rp.id = std::string(id);
        rp.mod_id = part->mod_id != nullptr ? std::string(part->mod_id) : "runtime";
        rp.label = part->label != nullptr ? std::string(part->label) : std::string{};
        rp.owner_tag = owner_tag;
        rp.item_hash = part->item_hash;
        rp.part_hash = part->part_hash;
        rp.slot_hash = part->slot_hash;
        rp.shop_hash = part->shop_hash != 0u ? part->shop_hash : kModShopCarShop;
        rp.list_hash = part->list_hash;
        rp.price = part->price;
        rp.has_price = part->has_price != 0;
        rp.strength = part->strength;
        rp.has_strength = part->has_strength != 0;
        rp.coverage = part->coverage;
        rp.dent_scale = part->dent_scale;
        rp.installed = false;
        rp.reason = "runtime_only";
        self->parts_.push_back(std::move(rp));
        return VISE_OK;
    } catch (...) {
        return VISE_ERR_OUT_OF_MEMORY;
    }
}

vise_status_t VISE_CALL ModShopRegistry::api_remove_part(void* ctx,
                                                         uint64_t owner_tag,
                                                         const char* id) noexcept
{
    if (ctx == nullptr || owner_tag == 0u || id == nullptr || id[0] == '\0')
        return VISE_ERR_INVALID_ARG;
    auto* self = static_cast<ModShopRegistry*>(ctx);
    std::lock_guard<std::recursive_mutex> lock(self->mutex_);
    const std::string_view key(id);
    for (auto it = self->parts_.begin(); it != self->parts_.end(); ++it) {
        if (it->owner_tag == owner_tag && it->id == key) {
            self->parts_.erase(it);
            return VISE_OK;
        }
    }
    return VISE_ERR_NOT_FOUND;
}

uint32_t VISE_CALL ModShopRegistry::api_clear_owner(void* ctx, uint64_t owner_tag) noexcept
{
    if (ctx == nullptr)
        return 0u;
    return static_cast<ModShopRegistry*>(ctx)->clear_owner(owner_tag);
}

vise_status_t VISE_CALL ModShopRegistry::api_stats(void* ctx, vise_modshop_stats_v1* out) noexcept
{
    if (ctx == nullptr || out == nullptr || out->size < sizeof(vise_modshop_stats_v1))
        return VISE_ERR_INVALID_ARG;
    *out = static_cast<ModShopRegistry*>(ctx)->get_stats();
    return VISE_OK;
}

int32_t VISE_CALL ModShopRegistry::api_set_price(void* ctx,
                                                 uint32_t item_hash,
                                                 uint32_t price) noexcept
{
    if (ctx == nullptr)
        return 0;
    return static_cast<ModShopRegistry*>(ctx)->set_price(item_hash, price) ? 1 : 0;
}

int32_t VISE_CALL ModShopRegistry::api_get_price(void* ctx,
                                                 uint32_t item_hash,
                                                 uint32_t* out_price) noexcept
{
    if (ctx == nullptr || out_price == nullptr)
        return 0;
    uint32_t p = 0u;
    if (!static_cast<ModShopRegistry*>(ctx)->get_price(item_hash, p))
        return 0;
    *out_price = p;
    return 1;
}

int32_t VISE_CALL ModShopRegistry::api_has_part(void* ctx, uint32_t part_hash) noexcept
{
    if (ctx == nullptr)
        return 0;
    return static_cast<ModShopRegistry*>(ctx)->has_part(part_hash) ? 1 : 0;
}

} // namespace vise::core
