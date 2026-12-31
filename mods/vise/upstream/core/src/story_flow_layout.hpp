#pragma once

#include <algorithm>
#include <cstddef>
#include <cstdint>

namespace vise::core::story_flow_layout {

inline constexpr uintptr_t flag_setter_rva = 0x03E95DE0u;
inline constexpr uintptr_t script_call_rva = 0x03DE1F10u;
inline constexpr uintptr_t new_object_rva = 0x007CD470u;
inline constexpr uintptr_t tls_index_rva = 0x06E08B2Cu;
inline constexpr uintptr_t young_heap_rva = 0x0ABCE178u;
inline constexpr uintptr_t old_heap_rva = 0x0ABCE1E8u;
inline constexpr uintptr_t gc_check_offset = 0x40u;

[[nodiscard]] inline bool mission_setter_matches(const uint8_t* code) noexcept
{
    return code[0] == 0x38 && code[1] == 0x0D && code[6] == 0x74 && code[7] == 0x06 &&
           code[8] == 0x88 && code[9] == 0x0D && code[14] == 0xC3;
}

[[nodiscard]] inline bool vm_call_matches(const uint8_t* code) noexcept
{
    constexpr uint8_t prefix[]{
        0x41,0x57,0x41,0x56,0x41,0x54,0x56,0x57,0x55,0x53,0x48,0x83,0xEC,0x30,
        0x48,0x8B,0x41,0x08,0x48,0x89,0xCE};
    constexpr uint8_t suffix[]{
        0x4C,0x89,0xCB,0x44,0x89,0xC5,0x49,0x89,0xD6,0x44,0x8B,0xB8,0x48,0x03,0x00,0x00};
    // The nine-byte TLS load is rewritten by DLL-mapped runners.
    return std::equal(prefix, prefix + sizeof(prefix), code) &&
           std::equal(suffix, suffix + sizeof(suffix), code + sizeof(prefix) + 9u);
}

[[nodiscard]] inline bool allocator_matches(const uint8_t* code) noexcept
{
    constexpr uint8_t prefix[]{
        0x56,0x57,0x53,0x48,0x83,0xEC,0x30,0x48,0x8D,0x5C,0x24,0x28,0x48,0x89,0xCE,
        0x48,0x89,0xD7,0x48,0x89,0xD1,0x4C,0x8D,0x44,0x24,0x20};
    return std::equal(prefix, prefix + sizeof(prefix), code);
}

enum class JumpCompletionDecision : uint8_t {
    wait,
    completed,
    restart_and_block,
    not_arrived_block,
};

struct JumpCompletionInput {
    bool busy;
    bool saw_busy;
    bool is_flow_running;
    bool arrived;
    bool grace_elapsed;
};

// Pure completion latch. A jump task can return before controller+56 goes busy,
// so the first idle samples wait out `grace_elapsed` unless busy was observed.
[[nodiscard]] inline JumpCompletionDecision evaluate_jump_completion(
    JumpCompletionInput in) noexcept
{
    if (in.busy)
        return JumpCompletionDecision::wait;
    if (!in.is_flow_running) {
        if (!in.saw_busy && !in.grace_elapsed)
            return JumpCompletionDecision::wait;
        return JumpCompletionDecision::restart_and_block;
    }
    if (in.arrived)
        return JumpCompletionDecision::completed;
    return JumpCompletionDecision::not_arrived_block;
}

[[nodiscard]] inline bool gc_check_matches(const uint8_t* code) noexcept
{
    constexpr int pattern[]{
        0x48,0x8B,0x05,-1,-1,-1,-1,0x48,0x89,0x1E,0x48,0x8D,0x88,0xFF,0xFF,0x1F,0x00,
        0x48,0x39,0xD8,0x0F,0x96,0xC0,0x48,0x39,0xD9,0x0F,0x93,0xC1,0x20,0xC1,0x80,
        0xF9,0x01,0x75,-1,0x48,0x2B,0x35,-1,-1,-1,-1};
    return std::equal(pattern, pattern + sizeof(pattern) / sizeof(*pattern), code,
                      [](int byte, uint8_t actual) { return byte < 0 || byte == actual; });
}

template<class MatchSlot>
[[nodiscard]] uintptr_t find_story_tls(uint32_t title_slot, MatchSlot&& match_slot) noexcept
{
    constexpr uint32_t slot_count = 128u;
    if (title_slot < slot_count) {
        if (const auto block = match_slot(title_slot))
            return block;
    }
    for (uint32_t slot = 0; slot < slot_count; ++slot) {
        if (slot != title_slot) {
            if (const auto block = match_slot(slot))
                return block;
        }
    }
    return 0;
}

} // namespace vise::core::story_flow_layout
