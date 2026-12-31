#pragma once

#include <array>
#include <cstddef>
#include <cstdint>
#include <optional>
#include <span>
#include <string_view>

namespace vise::core {

inline constexpr std::size_t max_pattern_bytes = 256;

enum class PatternError {
    none,
    empty,
    invalid_syntax,
    all_wildcards,
    too_long,
};

struct PatternByte {
    std::uint8_t value = 0;
    bool wildcard = false;
};

struct Pattern {
    std::array<PatternByte, max_pattern_bytes> bytes{};
    std::size_t length = 0;
};

struct PatternParseResult {
    PatternError error = PatternError::none;
    Pattern pattern{};
    std::size_t error_offset = 0;
};

// Parses space/tab-separated hex bytes (00-FF, upper or lower case) and
// '?' or '??' wildcards into a bounded Pattern.
PatternParseResult parse_pattern(std::string_view text) noexcept;

// Returns the first match offset >= start_offset within region, or std::nullopt.
std::optional<std::size_t> scan_pattern(std::span<const std::byte> region,
                                        const Pattern& pattern,
                                        std::size_t start_offset = 0) noexcept;

// Finds all matches (including overlapping matches, advancing by 1 byte after
// each hit). Writes up to out_offsets.size() offsets in ascending order and
// returns the total number of matches found in region.
std::size_t scan_all_patterns(std::span<const std::byte> region,
                              const Pattern& pattern,
                              std::span<std::size_t> out_offsets) noexcept;

// Reads a little-endian signed 32-bit displacement at instr_offset + disp_offset
// and resolves instr_offset + instr_length + disp if within [0, region.size()].
std::optional<std::size_t> resolve_rip_relative(std::span<const std::byte> region,
                                                std::size_t instr_offset,
                                                std::size_t disp_offset,
                                                std::size_t instr_length) noexcept;

} // namespace vise::core
