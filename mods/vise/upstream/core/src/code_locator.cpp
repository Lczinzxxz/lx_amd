#include <vise/code_locator.hpp>

#include <vise/pattern_scanner.hpp>

#include <algorithm>
#include <cstdio>
#include <limits>

namespace vise::core {
#if !defined(_WIN32) || defined(PENGVIN_NATIVE)
// PengVIn port (port/title_code.hpp): the title's own code at `site`, whatever PengVIn or another
// mod has patched or hooked there since.
extern "C" bool pengvin_vise_title_code(const void* site, uint8_t* out, size_t len) noexcept;
#endif
namespace {

std::string hex32(uint64_t value)
{
    char buffer[24];
    std::snprintf(buffer, sizeof(buffer), "0x%08llX", static_cast<unsigned long long>(value));
    return buffer;
}

const char* pattern_problem(PatternError error) noexcept
{
    switch (error) {
    case PatternError::none:
        return "none";
    case PatternError::empty:
        return "is empty";
    case PatternError::invalid_syntax:
        return "is not hex bytes and ??";
    case PatternError::all_wildcards:
        return "is all ??";
    case PatternError::too_long:
        return "is longer than 256 bytes";
    }
    return "does not parse";
}

std::string quoted(std::string_view name)
{
    return "'" + std::string(name) + "'";
}

// The code range holding all of [rva, rva + length), or null.
const CodeRange* code_range_of(std::span<const CodeRange> code, uint64_t rva,
                               uint64_t length) noexcept
{
    for (const auto& range : code) {
        const uint64_t range_end = static_cast<uint64_t>(range.rva) + range.size;
        if (rva >= range.rva && rva <= range_end && length <= range_end - rva)
            return &range;
    }
    return nullptr;
}

// Sorts and merges overlapping code ranges so a match inside an overlap is
// never counted twice. Adjacent (non-overlapping) ranges are kept separate.
std::vector<CodeRange> normalize_code_ranges(std::span<const CodeRange> code)
{
    std::vector<CodeRange> normalized;
    normalized.reserve(code.size());
    for (const auto& range : code) {
        if (range.size != 0u)
            normalized.push_back(range);
    }
    std::sort(normalized.begin(), normalized.end(), [](const CodeRange& a, const CodeRange& b) {
        if (a.rva != b.rva)
            return a.rva < b.rva;
        return a.size < b.size;
    });

    std::vector<CodeRange> merged;
    merged.reserve(normalized.size());
    for (const auto& range : normalized) {
        if (!merged.empty()) {
            const uint64_t prev_end =
                static_cast<uint64_t>(merged.back().rva) + merged.back().size;
            const uint64_t cur_end = static_cast<uint64_t>(range.rva) + range.size;
            if (range.rva < prev_end) {
                const uint64_t merged_size =
                    std::max(prev_end, cur_end) - merged.back().rva;
                if (merged_size <= std::numeric_limits<uint32_t>::max()) {
                    merged.back().size = static_cast<uint32_t>(merged_size);
                    continue;
                }
            }
        }
        merged.push_back(range);
    }
    return merged;
}

// The target of the little-endian rel32 displacement at `at` (the
// instruction ends right after it). Null when the displacement is not in the
// code or the target is not inside the image.
std::optional<uint32_t> rel32_target(const LocatorImage& image, uint64_t at) noexcept
{
    if (code_range_of(image.code, at, 4u) == nullptr)
        return std::nullopt;
    uint32_t raw = 0u;
#if !defined(_WIN32) || defined(PENGVIN_NATIVE)
    // PengVIn port: the displacement as the title has it, not one a patch over it wrote.
    uint8_t own[4]{};
    if (!pengvin_vise_title_code(image.image.data() + at, own, sizeof(own)))
        return std::nullopt;
    for (std::size_t i = 0; i < 4u; ++i)
        raw |= static_cast<uint32_t>(own[i]) << (8u * i);
#else
    for (std::size_t i = 0; i < 4u; ++i)
        raw |= static_cast<uint32_t>(std::to_integer<uint8_t>(image.image[at + i])) << (8u * i);
#endif
    const int64_t target =
        static_cast<int64_t>(at) + 4 + static_cast<int64_t>(static_cast<int32_t>(raw));
    if (target <= 0 || static_cast<uint64_t>(target) >= image.image.size() ||
        static_cast<uint64_t>(target) > std::numeric_limits<uint32_t>::max())
        return std::nullopt;
    return static_cast<uint32_t>(target);
}

// LMB 0.9's native relay: a jump over the function's first five bytes to an
// import stub (jmp qword ptr [rip + disp32], followed by int3 padding) whose
// aligned pointer slot lies inside the image. The rest of the function stays.
bool native_relay_at(const LocatorImage& image, uint32_t rva) noexcept
{
    if (code_range_of(image.code, rva, 5u) == nullptr ||
        std::to_integer<uint8_t>(image.image[rva]) != 0xE9u)
        return false;
    const auto stub = rel32_target(image, static_cast<uint64_t>(rva) + 1u);
    if (!stub.has_value() || code_range_of(image.code, *stub, 16u) == nullptr ||
        (*stub < static_cast<uint64_t>(rva) + 5u && static_cast<uint64_t>(*stub) + 16u > rva))
        return false;
    if (std::to_integer<uint8_t>(image.image[*stub]) != 0xFFu ||
        std::to_integer<uint8_t>(image.image[*stub + 1u]) != 0x25u)
        return false;
    for (std::size_t i = 6u; i < 16u; ++i) {
        if (std::to_integer<uint8_t>(image.image[*stub + i]) != 0xCCu)
            return false;
    }
    const auto slot = rel32_target(image, static_cast<uint64_t>(*stub) + 2u);
    if (!slot.has_value() || (*slot % 8u) != 0u || image.image.size() - *slot < 8u ||
        (*slot < static_cast<uint64_t>(*stub) + 16u && static_cast<uint64_t>(*slot) + 8u > *stub) ||
        (*slot < static_cast<uint64_t>(rva) + 5u && static_cast<uint64_t>(*slot) + 8u > rva))
        return false;
    return true;
}

bool code_matches(const LocatorImage& image, uint32_t rva, const Pattern& pattern) noexcept
{
    if (code_range_of(image.code, rva, pattern.length) == nullptr)
        return false;
#if !defined(_WIN32) || defined(PENGVIN_NATIVE)
    // PengVIn port: an expectation holds for the title's own code. PengVIn itself or another mod
    // may already have patched or hooked the function, and VISE's hook joins that detour chain.
    std::array<uint8_t, max_pattern_bytes> own{};
    if (pattern.length > own.size() ||
        !pengvin_vise_title_code(image.image.data() + rva, own.data(), pattern.length))
        return false;
    for (std::size_t i = 0; i < pattern.length; ++i) {
        if (!pattern.bytes[i].wildcard && own[i] != pattern.bytes[i].value)
            return false;
    }
#else
    std::size_t first = 0u;
    if (pattern.length >= 8u && native_relay_at(image, rva)) {
        std::size_t tail_literals = 0u;
        for (std::size_t i = 5u; i < pattern.length; ++i) {
            if (!pattern.bytes[i].wildcard)
                ++tail_literals;
        }
        if (tail_literals >= 3u)
            first = 5u;
    }
    for (std::size_t i = first; i < pattern.length; ++i) {
        if (!pattern.bytes[i].wildcard &&
            std::to_integer<uint8_t>(image.image[rva + i]) != pattern.bytes[i].value)
            return false;
    }
#endif
    return true;
}

uint16_t read_u16(std::span<const std::byte> bytes, std::size_t at) noexcept
{
    return static_cast<uint16_t>(std::to_integer<uint8_t>(bytes[at]) |
                                 (std::to_integer<uint8_t>(bytes[at + 1u]) << 8u));
}

uint32_t read_u32(std::span<const std::byte> bytes, std::size_t at) noexcept
{
    return static_cast<uint32_t>(read_u16(bytes, at)) |
           (static_cast<uint32_t>(read_u16(bytes, at + 2u)) << 16u);
}

} // namespace

std::optional<uint32_t> LocatorResult::rva(std::string_view name) const noexcept
{
    for (const auto& entry : found) {
        if (entry.name == name)
            return entry.rva;
    }
    return std::nullopt;
}

std::string check_locator(std::span<const LocatorStep> steps)
{
    if (steps.empty())
        return "the locator has no steps";
    if (steps.size() > locator_max_steps)
        return "the locator has more than " + std::to_string(locator_max_steps) + " steps";

    for (std::size_t i = 0; i < steps.size(); ++i) {
        const auto& step = steps[i];
        if (step.name.empty())
            return "step " + std::to_string(i + 1u) + " has no name";
        const std::string where = "step " + quoted(step.name);
        const auto earlier = [&](std::string_view name) {
            for (std::size_t j = 0; j < i; ++j) {
                if (steps[j].name == name)
                    return true;
            }
            return false;
        };
        if (earlier(step.name))
            return where + " uses a name an earlier step has";

        const bool scans = !step.scan.empty();
        if (scans == !step.from.empty())
            return where + " needs either scan or from";
        if (scans) {
            if (step.rel32 != 0u || step.offset != 0u)
                return where + ": rel32 and offset go with from";
            const auto parsed = parse_pattern(step.scan);
            if (parsed.error != PatternError::none)
                return where + ": the scan pattern " + pattern_problem(parsed.error);
            for (const auto& ref : step.refs) {
                if (!ref.to.empty() && !earlier(ref.to))
                    return where + " refers to " + quoted(ref.to) + ", which is not an earlier step";
            }
        } else {
            if (!earlier(step.from))
                return where + " starts from " + quoted(step.from) +
                       ", which is not an earlier step";
            if ((step.rel32 != 0u) == (step.offset != 0u))
                return where + " needs either rel32 or offset";
            for (const auto& ref : step.refs) {
                if (!ref.to.empty())
                    return where + ": refs go with scan";
            }
        }
        if (!step.expect.empty()) {
            const auto parsed = parse_pattern(step.expect);
            if (parsed.error != PatternError::none)
                return where + ": the expect pattern " + pattern_problem(parsed.error);
        }
    }
    return {};
}

LocatorResult locate_code(std::span<const LocatorStep> steps, const LocatorImage& image)
{
    LocatorResult result{};
    if (auto problem = check_locator(steps); !problem.empty()) {
        result.error = std::move(problem);
        return result;
    }
    if (image.code.empty()) {
        result.error = "there is no code to search";
        return result;
    }
    constexpr uint64_t max_rva_end = uint64_t{std::numeric_limits<uint32_t>::max()} + 1ull;
    for (const auto& range : image.code) {
        const uint64_t range_end = static_cast<uint64_t>(range.rva) + range.size;
        if (range_end > image.image.size() || range_end > max_rva_end) {
            result.error = "a code range lies outside the image";
            return result;
        }
    }

    const std::vector<CodeRange> normalized_code = normalize_code_ranges(image.code);
    const LocatorImage normalized_image{image.image, normalized_code};

    for (const auto& step : steps) {
        const std::string where = quoted(step.name);
        uint32_t address = 0u;

        if (!step.scan.empty()) {
            const Pattern pattern = parse_pattern(step.scan).pattern;
            std::vector<uint32_t> matches;
            std::size_t total = 0u;
            for (const auto& range : normalized_image.code) {
                const auto region = normalized_image.image.subspan(range.rva, range.size);
                std::size_t search_offset = 0u;
                while (search_offset <= region.size()) {
                    const auto hit = scan_pattern(region, pattern, search_offset);
                    if (!hit.has_value())
                        break;
                    ++total;
                    if (total > locator_max_matches)
                        break;
                    matches.push_back(range.rva + static_cast<uint32_t>(*hit));
                    search_offset = *hit + 1u;
                }
                if (total > locator_max_matches)
                    break;
            }
            if (total > locator_max_matches) {
                result.error = where + " matches more than " +
                               std::to_string(locator_max_matches) + " places in the code";
                return result;
            }

            bool filtered = false;
            for (const auto& ref : step.refs) {
                if (ref.to.empty())
                    continue;
                filtered = true;
                const uint32_t wanted = *result.rva(ref.to);
                std::erase_if(matches, [&](uint32_t match) {
                    const auto target = rel32_target(
                        normalized_image, static_cast<uint64_t>(match) + ref.rel32);
                    return !target.has_value() || *target != wanted;
                });
            }
            if (matches.size() != 1u) {
                if (total == 0u) {
                    result.error = where + " is not in the code";
                } else {
                    result.error = where + " matches " + std::to_string(total) + " places";
                    if (filtered)
                        result.error +=
                            ", " + std::to_string(matches.size()) + " with the expected references";
                    result.error += " (needs exactly 1)";
                }
                return result;
            }
            address = matches.front();
        } else {
            const uint32_t base = *result.rva(step.from);
            if (step.rel32 != 0u) {
                const uint64_t at = static_cast<uint64_t>(base) + step.rel32;
                const auto target = rel32_target(normalized_image, at);
                if (!target.has_value()) {
                    result.error = where + ": the displacement at " + hex32(at) +
                                   " is not in the code or points outside the image";
                    return result;
                }
                address = *target;
            } else {
                const uint64_t at = static_cast<uint64_t>(base) + step.offset;
                if (at >= normalized_image.image.size() ||
                    at > std::numeric_limits<uint32_t>::max()) {
                    result.error = where + " lies outside the image";
                    return result;
                }
                address = static_cast<uint32_t>(at);
            }
        }

        if (!step.expect.empty() &&
            !code_matches(normalized_image, address, parse_pattern(step.expect).pattern)) {
            result.error = where + ": the code at " + hex32(address) + " is not what it should be";
            return result;
        }
        result.found.push_back(LocatedAddress{step.name, address});
    }

    result.ok = true;
    return result;
}

std::vector<CodeRange> executable_code_ranges(std::span<const std::byte> headers,
                                              uint32_t image_size)
{
    constexpr uint32_t scn_mem_execute = 0x20000000u;
    constexpr std::size_t section_header_size = 40u;

    std::vector<CodeRange> ranges;
    if (headers.size() < 0x40u || std::to_integer<char>(headers[0]) != 'M' ||
        std::to_integer<char>(headers[1]) != 'Z')
        return ranges;
    const std::size_t pe = read_u32(headers, 0x3Cu);
    if (pe > headers.size() || headers.size() - pe < 24u || read_u32(headers, pe) != 0x00004550u)
        return ranges;
    const std::size_t section_count = read_u16(headers, pe + 6u);
    const std::size_t table = pe + 24u + read_u16(headers, pe + 20u);
    if (table > headers.size() ||
        (headers.size() - table) / section_header_size < section_count)
        return ranges;

    for (std::size_t i = 0; i < section_count; ++i) {
        const std::size_t at = table + i * section_header_size;
        const uint32_t virtual_size = read_u32(headers, at + 8u);
        const uint32_t rva = read_u32(headers, at + 12u);
        const uint32_t raw_size = read_u32(headers, at + 16u);
        const uint32_t characteristics = read_u32(headers, at + 36u);
        if ((characteristics & scn_mem_execute) == 0u || rva >= image_size)
            continue;
        uint32_t size = virtual_size != 0u ? virtual_size : raw_size;
        size = std::min(size, image_size - rva);
        if (size != 0u)
            ranges.push_back(CodeRange{rva, size});
    }
    return ranges;
}

} // namespace vise::core
