#pragma once

#include <cstddef>
#include <cstdint>
#include <mutex>
#include <string_view>

namespace vise {

// Fixed-table microsecond budget for named scopes (plugins, script ticks, subsystems).
// record() and end_frame() do not allocate. snapshot() copies under a mutex.
class PerfBudgetTracker {
public:
    static constexpr std::size_t max_slots = 64;
    static constexpr std::size_t window_size = 120;
    static constexpr std::size_t name_capacity = 64; // includes NUL
    static constexpr std::size_t diag_capacity = 384;
    static constexpr std::uint32_t top_contributor_count = 3;
    static constexpr std::uint64_t hitch_us = 4000;         // strictly above 4 ms
    static constexpr std::uint64_t severe_hitch_us = 16667; // strictly above one 60 Hz frame

    struct ScopeStats {
        char name[name_capacity]{};
        std::uint32_t sample_count = 0;
        std::uint32_t avg_us = 0;
        std::uint32_t p95_us = 0;
        std::uint32_t max_us = 0;
        std::uint32_t hitch_count = 0;
        std::uint32_t severe_hitch_count = 0;
    };

    struct Snapshot {
        std::uint32_t slot_count = 0;
        std::uint64_t frames = 0;
        std::uint64_t frame_hitch_count = 0;
        std::uint64_t frame_severe_count = 0;
        std::uint64_t last_frame_us = 0;
        char last_hitch[diag_capacity]{};
        ScopeStats scopes[max_slots]{};
    };

    PerfBudgetTracker() = default;
    PerfBudgetTracker(const PerfBudgetTracker&) = delete;
    PerfBudgetTracker& operator=(const PerfBudgetTracker&) = delete;

    // Appends one sample. Empty names are rejected. A new name past max_slots is rejected
    // and does not disturb existing scopes. Durations above uint32 max saturate.
    // Names longer than name_capacity - 1 are truncated; identical truncations share a slot.
    bool record(std::string_view name, std::uint64_t duration_us);

    // Closes the frame. Samples recorded since the previous end_frame() are that frame's cost.
    // When the sum is above hitch_us, last_hitch names the largest contributing scope.
    void end_frame();

    void reset();

    Snapshot snapshot() const;

private:
    struct Slot {
        bool used = false;
        char name[name_capacity]{};
        std::uint8_t name_len = 0;
        std::uint32_t count = 0;
        std::uint32_t head = 0; // next write index
        std::uint64_t frame_us = 0;
        std::uint32_t samples[window_size]{};
    };

    static bool name_eq(const Slot& slot, std::string_view name) noexcept;
    static void copy_name(Slot& slot, std::string_view name) noexcept;
    static void fill_scope(ScopeStats& out, const Slot& slot) noexcept;
    static std::uint32_t percentile95(const std::uint32_t* sorted, std::uint32_t count) noexcept;

    mutable std::mutex mutex_{};
    Slot slots_[max_slots]{};
    std::uint32_t slot_count_ = 0;
    std::uint64_t frames_ = 0;
    std::uint64_t frame_hitch_count_ = 0;
    std::uint64_t frame_severe_count_ = 0;
    std::uint64_t last_frame_us_ = 0;
    char last_hitch_[diag_capacity]{};
};

} // namespace vise
