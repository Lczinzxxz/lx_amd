// PengVIn port: what upstream StoryFlow::resolve (core/src/story_flow.cpp) reads out of the title's
// code, read from the title's own bytes.
//
// Upstream matches the code of the mission flag setter, the script call and the object allocator in
// memory, then decodes the RIP-relative displacements there to find the mission flag and the two
// script heaps. Under PengVIn the script call's first 14 bytes may hold the jump of PengVIn's own
// script hook (pengvin-runtime script_hook.rs), and any of these functions may carry another mod's
// hook. So the matches and the displacements both come from the title's own code (port/title_code.hpp,
// through `own_code`), never from a patch written over it.
#pragma once

#include "story_flow_layout.hpp"

#include <cstddef>
#include <cstdint>
#include <cstring>

namespace vise::core {

// How many bytes each upstream matcher in story_flow_layout.hpp reads from its start.
inline constexpr std::size_t story_setter_code_len = 15u;   // mission_setter_matches: code[0..14]
inline constexpr std::size_t story_vm_call_code_len = 46u;  // vm_call_matches: 21 + 9 + 16
inline constexpr std::size_t story_allocator_code_len = 26u; // allocator_matches
inline constexpr std::size_t story_gc_check_code_len = 43u;  // gc_check_matches

struct StoryCodeGlobals {
    std::uintptr_t mission_flag = 0u;
    std::uintptr_t young_heap = 0u;
    std::uintptr_t old_heap = 0u;
};

// Upstream's resolve over the title's own code. `own_code(at, out, len)` fills `out` with the
// title's own bytes at `at` (false when it cannot); `readable(at, size)` is upstream's readable().
// A global is 0 when its code did not match or it did not resolve, as upstream leaves it.
template<class OwnCode, class Readable>
[[nodiscard]] StoryCodeGlobals story_code_globals(std::uintptr_t image, OwnCode&& own_code,
                                                  Readable&& readable) noexcept
{
    using namespace story_flow_layout;
    const auto resolve_rip = [](std::uintptr_t address, const std::uint8_t* code, std::size_t operand) {
        std::int32_t displacement = 0;
        std::memcpy(&displacement, code + operand, sizeof(displacement));
        return address + operand + sizeof(std::int32_t) + displacement;
    };

    StoryCodeGlobals out{};
    const auto setter = image + flag_setter_rva;
    std::uint8_t setter_code[story_setter_code_len]{};
    if (own_code(setter, setter_code, sizeof(setter_code)) && mission_setter_matches(setter_code)) {
        const auto cmp = resolve_rip(setter, setter_code, 2u);
        if (cmp == resolve_rip(setter, setter_code, 10u) && readable(cmp, 1u))
            out.mission_flag = cmp;
    }

    // The allocator and its GC check, gc_check_offset bytes in, in one read.
    static_assert(story_allocator_code_len <= gc_check_offset);
    std::uint8_t vm_code[story_vm_call_code_len]{};
    std::uint8_t allocator_code[gc_check_offset + story_gc_check_code_len]{};
    const std::uint8_t* const gc_code = allocator_code + gc_check_offset;
    const auto gc = image + new_object_rva + gc_check_offset;
    if (own_code(image + script_call_rva, vm_code, sizeof(vm_code)) &&
        own_code(image + new_object_rva, allocator_code, sizeof(allocator_code)) &&
        vm_call_matches(vm_code) && allocator_matches(allocator_code) && gc_check_matches(gc_code)) {
        const auto young = resolve_rip(gc, gc_code, 3u);
        const auto old = resolve_rip(gc, gc_code, 39u);
        if (young == image + young_heap_rva && old == image + old_heap_rva &&
            readable(young, sizeof(std::uintptr_t)) && readable(old, sizeof(std::uintptr_t))) {
            out.young_heap = young;
            out.old_heap = old;
        }
    }
    return out;
}

} // namespace vise::core
