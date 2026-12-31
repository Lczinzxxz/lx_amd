#pragma once

#include <vise.hpp>

#include <algorithm>
#include <array>
#include <cmath>
#include <cstddef>
#include <cstdint>
#include <vector>

namespace vise_menu::tracker_logic {

inline constexpr std::size_t kMaxTrackerStripJobs = 16u;
inline constexpr std::size_t kTrackerStripStageCount = 4u;
// Clamped below the smallest inter-stage gap (0.35s) so a single hitch frame
// cannot expire multiple verification stages before the game world advances.
inline constexpr double kMaxTrackerStripTickStepSec = 0.25;

inline constexpr std::array<double, kTrackerStripStageCount> kTrackerStripStageDelaysSec = {
    0.15, // Stage 0: post-spawn tracker strip + ownership/stolen/alarm clear
    0.50, // Stage 1: tracker strip recheck
    1.20, // Stage 2: delayed unlock reassert + tracker strip + theft/alarm clear
    4.50, // Stage 3: final unlock reassert + tracker strip + theft/alarm clear
};

struct TrackerStripStageAction {
    bool strip_trackers = false;
    bool clear_theft_alarm = false;
    bool reassert_unlock = false;

    [[nodiscard]] constexpr bool any() const noexcept {
        return strip_trackers || clear_theft_alarm || reassert_unlock;
    }
};

struct TrackerStripJob {
    vise::NativeHandle vehicle{};
    double elapsed_sec = 0.0;
    std::size_t next_stage = 0u;
    bool strip_trackers = false;
    bool reassert_unlock = false;
};

[[nodiscard]] constexpr bool handles_same(vise::NativeHandle a, vise::NativeHandle b) noexcept {
    return a.lo == b.lo && a.hi == b.hi;
}

[[nodiscard]] constexpr TrackerStripStageAction action_for_stage(
    const TrackerStripJob& job, std::size_t stage) noexcept {
    switch (stage) {
        case 0u:
            return {job.strip_trackers, job.strip_trackers, false};
        case 1u:
            return {job.strip_trackers, false, false};
        case 2u:
        case 3u:
            return {job.strip_trackers, job.strip_trackers, job.reassert_unlock};
        default:
            return {};
    }
}

constexpr void skip_inactive_stages(TrackerStripJob& job) noexcept {
    while (job.next_stage < kTrackerStripStageCount &&
           !action_for_stage(job, job.next_stage).any()) {
        ++job.next_stage;
    }
}

// Non-blocking multi-stage queue for post-spawn tracker removal, ownership/alarm
// cleanup, and delayed unlock/hotwire reassertion. Bounded to kMaxTrackerStripJobs
// entries with handle deduplication (oldest job evicted on overflow).
class TrackerStripQueue {
public:
    bool enqueue(vise::NativeHandle vehicle, bool strip_trackers, bool reassert_unlock) {
        if (!vehicle.valid() || (!strip_trackers && !reassert_unlock)) {
            return false;
        }
        remove(vehicle);
        if (jobs_.size() >= kMaxTrackerStripJobs) {
            erase_at(0u);
        }
        TrackerStripJob job{};
        job.vehicle = vehicle;
        job.elapsed_sec = 0.0;
        job.next_stage = 0u;
        job.strip_trackers = strip_trackers;
        job.reassert_unlock = reassert_unlock;
        skip_inactive_stages(job);
        if (job.next_stage >= kTrackerStripStageCount) {
            return false;
        }
        jobs_.push_back(job);
        return true;
    }

    bool remove(vise::NativeHandle vehicle) noexcept {
        if (!vehicle.valid()) {
            return false;
        }
        for (std::size_t idx = 0u; idx < jobs_.size(); ++idx) {
            if (handles_same(jobs_[idx].vehicle, vehicle)) {
                erase_at(idx);
                return true;
            }
        }
        return false;
    }

    void clear() noexcept {
        jobs_.clear();
    }

    [[nodiscard]] bool empty() const noexcept {
        return jobs_.empty();
    }

    [[nodiscard]] std::size_t size() const noexcept {
        return jobs_.size();
    }

    [[nodiscard]] const std::vector<TrackerStripJob>& jobs() const noexcept {
        return jobs_;
    }

    template <typename ExistsFn, typename StageFn>
    void tick(double dt, ExistsFn&& entity_exists, StageFn&& on_stage) {
        if (jobs_.empty()) {
            return;
        }
        const double step_dt =
            (std::isfinite(dt) && dt > 0.0) ? std::min(dt, kMaxTrackerStripTickStepSec) : 0.0;
        if (step_dt <= 0.0) {
            return;
        }

        std::size_t i = 0u;
        while (i < jobs_.size()) {
            TrackerStripJob& job = jobs_[i];
            job.elapsed_sec += step_dt;
            skip_inactive_stages(job);
            if (job.next_stage >= kTrackerStripStageCount) {
                erase_at(i);
                continue;
            }
            if (job.elapsed_sec < kTrackerStripStageDelaysSec[job.next_stage]) {
                ++i;
                continue;
            }
            const vise::NativeHandle veh = job.vehicle;
            if (!entity_exists(veh)) {
                erase_at(i);
                continue;
            }
            const std::size_t stage = job.next_stage;
            const TrackerStripStageAction action = action_for_stage(job, stage);
            ++job.next_stage;
            skip_inactive_stages(job);
            const bool done = (job.next_stage >= kTrackerStripStageCount);
            if (done) {
                erase_at(i);
            } else {
                ++i;
            }
            if (action.any()) {
                on_stage(veh, stage, action);
            }
        }
    }

private:
    void erase_at(std::size_t idx) noexcept {
        if (idx >= jobs_.size()) {
            return;
        }
        for (std::size_t k = idx + 1u; k < jobs_.size(); ++k) {
            jobs_[k - 1u] = jobs_[k];
        }
        jobs_.pop_back();
    }

    std::vector<TrackerStripJob> jobs_;
};

} // namespace vise_menu::tracker_logic
