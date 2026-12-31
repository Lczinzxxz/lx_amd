#pragma once

// Finds addresses in a game's code by byte patterns instead of fixed RVAs, so
// a feature keeps working after a game update moves the code around. A
// locator is a list of steps, each naming one address:
//
//   scan    `scan` must match exactly one place in the image's executable
//           code. `refs` can narrow the matches down: each keeps only the
//           matches whose rel32 displacement at match+rel32 points at an
//           earlier step's address.
//   from    starts at an earlier step's address, then either
//             rel32   the target of the 4-byte displacement at from+rel32,
//                     which must end its instruction (call, jmp, or an
//                     instruction with a [rip+disp32] operand and no
//                     immediate after it), or
//             offset  from+offset.
//
// When `expect` is set, the bytes at the address must match it as well.
// Patterns are hex bytes and ?? (see vise/pattern_scanner.hpp). Only the
// executable code is ever read, so data addresses (a vtable, a lock) can only
// be reached through rel32.
//
// The patterns themselves are build data: profiles carry them as `locate`
// lists (hooks.script_context.locate, hooks.hud_hint.locate; see
// vise/profile.hpp), so the profile for a new game build can reuse the last
// build's patterns instead of new fixed addresses.

#include <array>
#include <cstddef>
#include <cstdint>
#include <optional>
#include <span>
#include <string>
#include <string_view>
#include <vector>

namespace vise::core {

struct LocatorRef {
    uint32_t rel32 = 0u;
    std::string to{}; // an earlier step; empty: unused
};

struct LocatorStep {
    std::string name{};
    std::string scan{};
    std::array<LocatorRef, 2> refs{};
    std::string from{};
    uint32_t rel32 = 0u;
    uint32_t offset = 0u;
    std::string expect{};
};

// Part of the image that holds code, by RVA.
struct CodeRange {
    uint32_t rva = 0u;
    uint32_t size = 0u;
};

// The image as it sits in memory: `image` starts at the image base and spans
// SizeOfImage bytes, but only the `code` ranges are ever read.
struct LocatorImage {
    std::span<const std::byte> image;
    std::span<const CodeRange> code;
};

inline constexpr std::size_t locator_max_steps = 32u;
// A scan that matches more places than this is refused before `refs` runs.
inline constexpr std::size_t locator_max_matches = 64u;

// `name` points into the steps that were run.
struct LocatedAddress {
    std::string_view name;
    uint32_t rva = 0u;
};

struct LocatorResult {
    bool ok = false;
    std::vector<LocatedAddress> found; // in step order
    std::string error;                 // when !ok: which step failed and why

    std::optional<uint32_t> rva(std::string_view name) const noexcept;
};

// Checks a locator without an image: every step named, no name used twice,
// each step either scans or starts from an earlier one, refs and from name
// earlier steps, every pattern parses. Returns "" when it is well formed.
std::string check_locator(std::span<const LocatorStep> steps);

// Runs the steps in order. Stops at the first step that fails.
LocatorResult locate_code(std::span<const LocatorStep> steps, const LocatorImage& image);

// The executable sections a PE image's headers list (VirtualAddress and
// VirtualSize, the in-memory layout), clipped to `image_size`. Empty when the
// headers don't parse.
std::vector<CodeRange> executable_code_ranges(std::span<const std::byte> headers,
                                              uint32_t image_size);

} // namespace vise::core
