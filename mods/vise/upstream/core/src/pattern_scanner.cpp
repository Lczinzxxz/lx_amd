#include <vise/pattern_scanner.hpp>

#include <bit>
#include <cstring>

namespace vise::core {
namespace {

constexpr bool is_pattern_space(char c) noexcept
{
    return c == ' ' || c == '\t';
}

constexpr int hex_nibble(char c) noexcept
{
    if (c >= '0' && c <= '9')
        return c - '0';
    if (c >= 'a' && c <= 'f')
        return 10 + (c - 'a');
    if (c >= 'A' && c <= 'F')
        return 10 + (c - 'A');
    return -1;
}

bool matches_at(std::span<const std::byte> region,
                std::size_t offset,
                const Pattern& pattern,
                std::size_t skip_index) noexcept
{
    for (std::size_t i = 0; i < pattern.length; ++i) {
        if (i == skip_index || pattern.bytes[i].wildcard)
            continue;
        if (std::to_integer<std::uint8_t>(region[offset + i]) != pattern.bytes[i].value)
            return false;
    }
    return true;
}

} // namespace

PatternParseResult parse_pattern(std::string_view text) noexcept
{
    PatternParseResult result{};
    std::size_t pos = 0;
    bool has_concrete_byte = false;

    while (pos < text.size()) {
        while (pos < text.size() && is_pattern_space(text[pos]))
            ++pos;
        if (pos >= text.size())
            break;

        const std::size_t token_start = pos;
        while (pos < text.size() && !is_pattern_space(text[pos]))
            ++pos;
        const std::string_view token = text.substr(token_start, pos - token_start);

        PatternByte byte{};
        if (token == "?" || token == "??") {
            byte.value = 0;
            byte.wildcard = true;
        } else if (token.size() == 2) {
            const int hi = hex_nibble(token[0]);
            const int lo = hex_nibble(token[1]);
            if (hi < 0 || lo < 0) {
                result.error = PatternError::invalid_syntax;
                result.pattern = {};
                result.error_offset = token_start;
                return result;
            }
            byte.value = static_cast<std::uint8_t>((hi << 4) | lo);
            byte.wildcard = false;
            has_concrete_byte = true;
        } else {
            result.error = PatternError::invalid_syntax;
            result.pattern = {};
            result.error_offset = token_start;
            return result;
        }

        if (result.pattern.length >= max_pattern_bytes) {
            result.error = PatternError::too_long;
            result.pattern = {};
            result.error_offset = token_start;
            return result;
        }

        result.pattern.bytes[result.pattern.length++] = byte;
    }

    if (result.pattern.length == 0) {
        result.error = PatternError::empty;
        result.error_offset = 0;
        return result;
    }

    if (!has_concrete_byte) {
        result.error = PatternError::all_wildcards;
        result.pattern = {};
        result.error_offset = 0;
        return result;
    }

    result.error = PatternError::none;
    result.error_offset = 0;
    return result;
}

std::optional<std::size_t> scan_pattern(std::span<const std::byte> region,
                                        const Pattern& pattern,
                                        std::size_t start_offset) noexcept
{
    if (pattern.length == 0 || pattern.length > max_pattern_bytes)
        return std::nullopt;
    if (start_offset > region.size() || pattern.length > region.size() - start_offset)
        return std::nullopt;

    std::size_t anchor = pattern.length;
    for (std::size_t i = 0; i < pattern.length; ++i) {
        if (!pattern.bytes[i].wildcard) {
            anchor = i;
            break;
        }
    }

    // Hand-constructed all-wildcard patterns match immediately within bounds.
    if (anchor == pattern.length)
        return start_offset;

    const std::size_t last_start = region.size() - pattern.length;
    const int anchor_byte = static_cast<int>(pattern.bytes[anchor].value);
    std::size_t offset = start_offset;

    while (offset <= last_start) {
        const std::size_t remaining = (last_start - offset) + 1;
        const void* hit = std::memchr(region.data() + offset + anchor, anchor_byte, remaining);
        if (hit == nullptr)
            return std::nullopt;

        const auto hit_pos =
            static_cast<std::size_t>(static_cast<const std::byte*>(hit) - region.data());
        const std::size_t candidate = hit_pos - anchor;

        if (matches_at(region, candidate, pattern, anchor))
            return candidate;

        if (candidate == last_start)
            break;
        offset = candidate + 1;
    }

    return std::nullopt;
}

std::size_t scan_all_patterns(std::span<const std::byte> region,
                              const Pattern& pattern,
                              std::span<std::size_t> out_offsets) noexcept
{
    if (pattern.length == 0 || pattern.length > max_pattern_bytes)
        return 0;

    std::size_t total_matches = 0;
    std::size_t offset = 0;

    while (offset <= region.size()) {
        const auto match = scan_pattern(region, pattern, offset);
        if (!match.has_value())
            break;

        if (total_matches < out_offsets.size())
            out_offsets[total_matches] = *match;
        ++total_matches;

        offset = *match + 1;
    }

    return total_matches;
}

std::optional<std::size_t> resolve_rip_relative(std::span<const std::byte> region,
                                                std::size_t instr_offset,
                                                std::size_t disp_offset,
                                                std::size_t instr_length) noexcept
{
    constexpr std::size_t disp_size = sizeof(std::int32_t);

    if (instr_offset > region.size())
        return std::nullopt;
    if (instr_length > region.size() - instr_offset)
        return std::nullopt;
    if (disp_offset > instr_length || disp_size > instr_length - disp_offset)
        return std::nullopt;

    const std::size_t pos = instr_offset + disp_offset;
    const std::uint32_t raw =
        static_cast<std::uint32_t>(std::to_integer<std::uint8_t>(region[pos])) |
        (static_cast<std::uint32_t>(std::to_integer<std::uint8_t>(region[pos + 1])) << 8U) |
        (static_cast<std::uint32_t>(std::to_integer<std::uint8_t>(region[pos + 2])) << 16U) |
        (static_cast<std::uint32_t>(std::to_integer<std::uint8_t>(region[pos + 3])) << 24U);
    const auto disp = std::bit_cast<std::int32_t>(raw);

    const std::size_t next_rip = instr_offset + instr_length;
    if (disp >= 0) {
        const auto delta = static_cast<std::size_t>(disp);
        if (delta > region.size() - next_rip)
            return std::nullopt;
        return next_rip + delta;
    }

    // Negate via two's complement in uint32_t to handle INT32_MIN safely.
    const std::uint32_t magnitude_u32 = (~raw) + 1U;
    const auto magnitude = static_cast<std::size_t>(magnitude_u32);
    if (magnitude > next_rip)
        return std::nullopt;
    return next_rip - magnitude;
}

} // namespace vise::core
