#pragma once

// PengVIn port: caches threads positively rejected as non-story within one frame while Story Flow
// is pending. Keeping PengVIn's script hook unlatched during Story Flow's refresh window would
// otherwise re-probe every non-story thread on every interpreter entry (each probe enters
// invoke_guarded / sigsetjmp and calls host->memory.is_readable).
//
// Only threads explicitly confirmed as non-story by StoryFlow::tick_probe() are recorded here:
// the story thread itself (including repeated same-frame visits during jump busy-pulse polling)
// and early returns (such as vm_state != 1 or mutex contention) are never throttled.

#include <array>
#include <cstddef>
#include <cstdint>

namespace vise::port {

struct StoryObserverFilter {
    static constexpr std::size_t kCapacity = 64u;

    uint32_t frame = 0u;
    bool has_frame = false;
    std::array<uintptr_t, kCapacity> non_story{};
    std::size_t count = 0u;

    void reset() noexcept
    {
        has_frame = false;
        count = 0u;
    }

    // Returns true if `thread` was already rejected as non-story in `cur_frame`.
    // Resets the per-frame cache when `cur_frame` changes.
    [[nodiscard]] bool is_non_story(uintptr_t thread, uint32_t cur_frame) noexcept
    {
        if (thread == 0u)
            return true;
        if (!has_frame || cur_frame != frame) {
            frame = cur_frame;
            has_frame = true;
            count = 0u;
            return false;
        }
        for (std::size_t i = 0u; i < count; ++i) {
            if (non_story[i] == thread)
                return true;
        }
        return false;
    }

    // Records `thread` as a confirmed non-story thread for `cur_frame` (up to kCapacity distinct
    // non-story threads per frame; additional threads beyond kCapacity remain uncached and are
    // still safely probed).
    void note_non_story(uintptr_t thread, uint32_t cur_frame) noexcept
    {
        if (thread == 0u)
            return;
        if (!has_frame || cur_frame != frame) {
            frame = cur_frame;
            has_frame = true;
            count = 0u;
        }
        for (std::size_t i = 0u; i < count; ++i) {
            if (non_story[i] == thread)
                return;
        }
        if (count < kCapacity)
            non_story[count++] = thread;
    }
};

} // namespace vise::port
