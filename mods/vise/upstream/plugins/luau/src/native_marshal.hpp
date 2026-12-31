#pragma once

#include <vise.h>

#include <array>
#include <cstddef>
#include <cstdint>
#include <limits>
#include <string_view>

namespace vise::luau {

inline int hex_digit(char ch) noexcept
{
    if (ch >= '0' && ch <= '9')
        return ch - '0';
    if (ch >= 'a' && ch <= 'f')
        return 10 + (ch - 'a');
    if (ch >= 'A' && ch <= 'F')
        return 10 + (ch - 'A');
    return -1;
}

inline bool parse_hex_u64(std::string_view raw, uint64_t& out) noexcept
{
    if (raw.size() < 3u || raw[0] != '0' || (raw[1] != 'x' && raw[1] != 'X'))
        return false;
    const std::size_t hex_len = raw.size() - 2u;
    if (hex_len == 0u || hex_len > 16u)
        return false;
    uint64_t value = 0;
    for (std::size_t i = 2u; i < raw.size(); ++i) {
        const int digit = hex_digit(raw[i]);
        if (digit < 0)
            return false;
        value = (value << 4u) | static_cast<uint64_t>(digit);
    }
    out = value;
    return true;
}

inline bool parse_u64_string(std::string_view raw, uint64_t& out) noexcept
{
    if (raw.empty())
        return false;
    if (raw.size() >= 2u && raw[0] == '0' && (raw[1] == 'x' || raw[1] == 'X'))
        return parse_hex_u64(raw, out);
    uint64_t value = 0;
    for (char ch : raw) {
        if (ch < '0' || ch > '9')
            return false;
        const auto digit = static_cast<uint64_t>(ch - '0');
        if (value > (std::numeric_limits<uint64_t>::max() - digit) / 10u)
            return false;
        value = value * 10u + digit;
    }
    out = value;
    return true;
}

inline bool parse_i64_string(std::string_view raw, int64_t& out) noexcept
{
    if (raw.empty())
        return false;
    if (raw[0] == '-') {
        uint64_t mag = 0;
        if (!parse_u64_string(raw.substr(1u), mag))
            return false;
        constexpr uint64_t max_neg =
            static_cast<uint64_t>(std::numeric_limits<int64_t>::max()) + 1u;
        if (mag > max_neg)
            return false;
        out = static_cast<int64_t>(0u - mag);
        return true;
    }
    if (raw.size() >= 2u && raw[0] == '0' && (raw[1] == 'x' || raw[1] == 'X')) {
        uint64_t bits = 0;
        if (!parse_hex_u64(raw, bits))
            return false;
        out = static_cast<int64_t>(bits);
        return true;
    }
    uint64_t mag = 0;
    if (!parse_u64_string(raw, mag) ||
        mag > static_cast<uint64_t>(std::numeric_limits<int64_t>::max())) {
        return false;
    }
    out = static_cast<int64_t>(mag);
    return true;
}

inline void format_hex_u64(uint64_t value, std::array<char, 18>& out) noexcept
{
    static constexpr char digits[] = "0123456789ABCDEF";
    out[0] = '0';
    out[1] = 'x';
    for (std::size_t i = 0; i < 16u; ++i) {
        const auto shift = static_cast<unsigned>((15u - i) * 4u);
        out[2u + i] = digits[(value >> shift) & 0x0Fu];
    }
}

inline std::string_view trim_ascii_sig(std::string_view text) noexcept
{
    while (!text.empty() && (text.front() == ' ' || text.front() == '\t'))
        text.remove_prefix(1u);
    while (!text.empty() && (text.back() == ' ' || text.back() == '\t'))
        text.remove_suffix(1u);
    return text;
}

// Marshaled slot types for vise.native.call / vise.native.interface_call.
enum class NativeSlotType : uint8_t {
    i32,
    u32,
    boolean,
    f32,
    i64,
    u64,
    handle,
    vec3,
    buffer,
    script_struct,
    string,
};

struct ParsedSignature {
    std::array<NativeSlotType, VISE_NATIVE_MAX_ARGS> args{};
    std::size_t arg_type_count = 0;
    std::size_t arg_slot_count = 0;
    std::size_t arg_lua_count = 0;

    std::array<NativeSlotType, VISE_NATIVE_MAX_RETURNS> rets{};
    std::size_t ret_type_count = 0;
    std::size_t ret_slot_count = 0;
    std::size_t ret_lua_count = 0;
};

inline bool parse_slot_type(std::string_view token, NativeSlotType& out, std::size_t& out_slots,
                            std::size_t& out_lua_values) noexcept
{
    if (token == "i32") {
        out = NativeSlotType::i32;
        out_slots = 1u;
        out_lua_values = 1u;
        return true;
    }
    if (token == "u32") {
        out = NativeSlotType::u32;
        out_slots = 1u;
        out_lua_values = 1u;
        return true;
    }
    if (token == "b" || token == "bool") {
        out = NativeSlotType::boolean;
        out_slots = 1u;
        out_lua_values = 1u;
        return true;
    }
    if (token == "f32") {
        out = NativeSlotType::f32;
        out_slots = 1u;
        out_lua_values = 1u;
        return true;
    }
    if (token == "i64") {
        out = NativeSlotType::i64;
        out_slots = 1u;
        out_lua_values = 1u;
        return true;
    }
    if (token == "u64") {
        out = NativeSlotType::u64;
        out_slots = 1u;
        out_lua_values = 1u;
        return true;
    }
    if (token == "h" || token == "handle") {
        out = NativeSlotType::handle;
        out_slots = 2u;
        out_lua_values = 1u;
        return true;
    }
    if (token == "v3" || token == "vec3") {
        out = NativeSlotType::vec3;
        out_slots = 2u;
        out_lua_values = 3u;
        return true;
    }
    if (token == "buf" || token == "buffer") {
        out = NativeSlotType::buffer;
        out_slots = 1u;
        out_lua_values = 1u;
        return true;
    }
    if (token == "sbuf") {
        out = NativeSlotType::script_struct;
        out_slots = 1u;
        out_lua_values = 1u;
        return true;
    }
    if (token == "str" || token == "string") {
        out = NativeSlotType::string;
        out_slots = 1u;
        out_lua_values = 1u;
        return true;
    }
    return false;
}

template <std::size_t MaxSlots>
inline bool parse_type_list(std::string_view list,
                            std::array<NativeSlotType, MaxSlots>& out_types,
                            std::size_t& out_type_count,
                            std::size_t& out_slot_count,
                            std::size_t& out_lua_count,
                            const char*& err_msg) noexcept
{
    out_type_count = 0;
    out_slot_count = 0;
    out_lua_count = 0;
    list = trim_ascii_sig(list);
    if (list.empty())
        return true;

    std::size_t pos = 0;
    while (true) {
        const std::size_t comma = list.find(',', pos);
        const std::string_view token = trim_ascii_sig(
            comma == std::string_view::npos ? list.substr(pos) : list.substr(pos, comma - pos));
        if (token.empty()) {
            err_msg = "empty type token in native signature";
            return false;
        }
        NativeSlotType type{};
        std::size_t slots = 0;
        std::size_t lua_values = 0;
        if (!parse_slot_type(token, type, slots, lua_values)) {
            err_msg = "unknown type in native signature";
            return false;
        }
        if (out_slot_count + slots > MaxSlots || out_type_count >= MaxSlots) {
            err_msg = "native signature exceeds slot capacity";
            return false;
        }
        out_types[out_type_count++] = type;
        out_slot_count += slots;
        out_lua_count += lua_values;

        if (comma == std::string_view::npos)
            break;
        pos = comma + 1u;
    }
    return true;
}

inline bool parse_signature(std::string_view sig,
                            ParsedSignature& out,
                            const char*& err_msg) noexcept
{
    const std::size_t arrow = sig.find("->");
    if (arrow == std::string_view::npos) {
        err_msg = "native signature must contain '->'";
        return false;
    }
    if (!parse_type_list(sig.substr(0, arrow), out.args, out.arg_type_count, out.arg_slot_count,
                         out.arg_lua_count, err_msg)) {
        return false;
    }
    if (!parse_type_list(sig.substr(arrow + 2u), out.rets, out.ret_type_count, out.ret_slot_count,
                         out.ret_lua_count, err_msg)) {
        return false;
    }
    for (std::size_t i = 0; i < out.ret_type_count; ++i) {
        if (out.rets[i] == NativeSlotType::buffer || out.rets[i] == NativeSlotType::script_struct) {
            err_msg = "buf is only allowed as a native argument";
            return false;
        }
    }
    return true;
}

} // namespace vise::luau
