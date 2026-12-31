#pragma once

#include <algorithm>
#include <array>
#include <chrono>
#include <cstdint>
#include <limits>
#include <optional>

namespace vise::core {

enum class ScriptTickDecision {
    not_due,
    defer,
    dispatch_rich,
    dispatch_ped_only,
    dispatch_fallback,
};

// Decides which script thread is worth probing once a full rich thread
// (ped + object + vehicle, and a tick that actually dispatched as rich)
// has been seen. The script-tick hook is single-threaded under the bridge
// lock; this type has no atomics and is reset with the bridge.
//
// Two stamps, on purpose:
//   last_seen       — the pinned thread was entered (including ticks that
//                     were not due). Refreshed so a live thread is not
//                     treated as gone between dues.
//   last_qualified  — the pinned thread last dispatched as rich.
//                     A script_context miss does not refresh either stamp's
//                     qualification, so a thread that keeps running but no
//                     longer has a container drops the pin after the window.
// A due visit of the pinned pointer always probes. If that address was
// reused by a non-rich script, the pin clears on that visit.
struct RichThreadPin {
    using Clock = std::chrono::steady_clock;
    using TimePoint = Clock::time_point;
    using Duration = Clock::duration;

    static constexpr int kFallbackIntervals = 3;
    static constexpr auto kMinFallback = std::chrono::milliseconds(50);

    enum class Gate : uint8_t {
        skip,     // due, pin held, this is not the pinned thread: do not probe
        proceed,  // caller applies the normal due / not-due path
    };

    uintptr_t pinned = 0u;
    TimePoint last_seen{};
    TimePoint last_qualified{};
    bool seen_valid = false;
    bool qualified_valid = false;

    void reset() noexcept
    {
        *this = {};
    }

    static Duration fallback_window(Duration tick_interval) noexcept
    {
        const Duration floor = std::chrono::duration_cast<Duration>(kMinFallback);
        if (tick_interval <= Duration::zero())
            return floor;
        if (tick_interval >= Duration::max() / kFallbackIntervals)
            return Duration::max();
        const Duration scaled = tick_interval * kFallbackIntervals;
        return (scaled > floor) ? scaled : floor;
    }

    // `due` is the same predicate the hook uses (`ScriptTickScheduler::is_due`).
    Gate observe(TimePoint now, Duration tick_interval, uintptr_t thread, bool due) noexcept
    {
        if (pinned != 0u && thread == pinned) {
            if (!due) {
                if (!seen_valid || now > last_seen) {
                    last_seen = now;
                    seen_valid = true;
                }
                if (qualified_aged(now, tick_interval))
                    reset();
            }
            return Gate::proceed;
        }

        if (!due || pinned == 0u)
            return Gate::proceed;

        if (held(now, tick_interval))
            return Gate::skip;

        reset();
        return Gate::proceed;
    }

    // Due tick reached this thread, but TLS or script_context refused it.
    // Does not refresh the pin. Drops it once the qualify window has elapsed
    // so later threads in the same burst can be acquired.
    void note_context_blocked(TimePoint now, Duration tick_interval, uintptr_t thread) noexcept
    {
        if (pinned != 0u && thread == pinned) {
            if (qualified_aged(now, tick_interval))
                reset();
        } else {
            forget_candidate(thread);
        }
    }

    // Result of a real probe of `thread` on a due tick.
    // Require two clean rich probes before granting the pin. The title can
    // enter the same thread twice in one frame, so compare frame IDs when known.
    void note_probed(TimePoint now, uintptr_t thread, bool rich,
                     std::optional<uint32_t> frame = std::nullopt) noexcept
    {
        if (thread == 0u)
            return;
        if (!rich) {
            if (thread == pinned)
                reset();
            else
                forget_candidate(thread);
            return;
        }
        if (thread != pinned) {
            auto* candidate = find_candidate(thread);
            if (!candidate) {
                candidate = find_candidate(0u);
                if (!candidate) {
                    candidate = &*std::min_element(
                        candidates_.begin(), candidates_.end(),
                        [](const Candidate& a, const Candidate& b) { return a.seen < b.seen; });
                }
                *candidate = {thread, now, frame};
                return;
            }
            if (now <= candidate->seen || (frame && candidate->frame == frame))
                return;
            // A pointer observed before a long pause may have been reused.
            if (candidate->seen <= TimePoint::max() - kCandidateMaxGap &&
                now >= candidate->seen + kCandidateMaxGap) {
                *candidate = {thread, now, frame};
                return;
            }
            candidates_ = {};
        }
        pinned = thread;
        last_seen = now;
        last_qualified = now;
        seen_valid = true;
        qualified_valid = true;
    }

    bool held(TimePoint now, Duration tick_interval) const noexcept
    {
        return pinned != 0u && seen_valid && qualified_valid &&
               !aged(now, last_seen, tick_interval) &&
               !aged(now, last_qualified, tick_interval);
    }

    // The time held() stays true until if nothing more is observed:
    // held(now) == (now < hold_deadline()) for any now not before the stamps.
    // TimePoint::min() when the pin is not held at all.
    TimePoint hold_deadline(Duration tick_interval) const noexcept
    {
        if (pinned == 0u || !seen_valid || !qualified_valid)
            return TimePoint::min();
        const TimePoint first = (last_seen < last_qualified) ? last_seen : last_qualified;
        const Duration window = fallback_window(tick_interval);
        if (first > TimePoint::max() - window)
            return TimePoint::max();
        return first + window;
    }

    bool is_candidate(uintptr_t thread) const noexcept
    {
        return pinned == 0u && thread != 0u &&
               std::any_of(candidates_.begin(), candidates_.end(),
                           [thread](const Candidate& candidate) { return candidate.thread == thread; });
    }

private:
    static constexpr auto kCandidateMaxGap = std::chrono::seconds(1);

    struct Candidate {
        uintptr_t thread = 0u;
        TimePoint seen{};
        std::optional<uint32_t> frame;
    };

    std::array<Candidate, 8> candidates_{};

    Candidate* find_candidate(uintptr_t thread) noexcept
    {
        for (auto& candidate : candidates_) {
            if (candidate.thread == thread)
                return &candidate;
        }
        return nullptr;
    }

    void forget_candidate(uintptr_t thread) noexcept
    {
        if (auto* const candidate = find_candidate(thread))
            *candidate = {};
    }

    bool qualified_aged(TimePoint now, Duration tick_interval) const noexcept
    {
        if (!qualified_valid)
            return true;
        return aged(now, last_qualified, tick_interval);
    }

    static bool aged(TimePoint now, TimePoint stamp, Duration tick_interval) noexcept
    {
        if (now < stamp)
            return false;
        const Duration window = fallback_window(tick_interval);
        if (stamp > TimePoint::max() - window)
            return false;
        return now >= stamp + window;
    }
};

constexpr bool is_dispatch_decision(ScriptTickDecision decision) noexcept
{
    return decision == ScriptTickDecision::dispatch_rich ||
           decision == ScriptTickDecision::dispatch_ped_only ||
           decision == ScriptTickDecision::dispatch_fallback;
}

// Frame-rate-independent deferral state machine for script-thread tick dispatch.
//
// When a tick is due (`is_due`: at or just before `next_tick`), a full rich script (running VM with
// ped, object, and vehicle task tokens) dispatches immediately. Non-rich scripts
// start a burst deferral window anchored at `first_deferred_at` (the first
// due call of the current burst, independent of the inter-frame gap). This
// guarantees that even at 5-20 FPS (50-200ms frame times), ambient scripts at
// the start of a frame burst do not preempt the rich gameplay script arriving
// 1-3ms later, while main-menu / loading screens still fall back cleanly after
// `fallback_defer_wait` or `fallback_max_deferred_calls`.
struct ScriptTickScheduler {
    using Clock = std::chrono::steady_clock;
    using TimePoint = Clock::time_point;
    using Duration = Clock::duration;

    static constexpr auto kDefaultPedOnlyDeferWait = std::chrono::milliseconds(15);
    static constexpr auto kDefaultFallbackDeferWait = std::chrono::milliseconds(80);
    static constexpr uint32_t kDefaultFallbackMaxDeferredCalls = 256u;

    Duration tick_interval = std::chrono::duration_cast<Duration>(
        std::chrono::duration<double>(1.0 / 60.0));
    Duration ped_only_defer_wait = kDefaultPedOnlyDeferWait;
    Duration fallback_defer_wait = kDefaultFallbackDeferWait;
    uint32_t fallback_max_deferred_calls = kDefaultFallbackMaxDeferredCalls;

    // game_tick = frame: a visit of the pinned rich thread or a qualifying
    // candidate can tick before the fixed deadline. With no candidate or pin,
    // the time-based interval picks the thread. Set from the config after reset.
    bool every_frame = false;
    // A cheap first filter for a pinned thread entered twice in one frame. The
    // game does enter it twice in some frames, sometimes just over 1 ms apart,
    // so the hook also compares the game's frame number (`ticked_in_frame`).
    static constexpr auto kMinFrameGap = std::chrono::milliseconds(1);
    // The game frame number (MISC::GET_FRAME_COUNT) of the last tick, if known.
    uint32_t last_tick_frame = 0u;
    bool tick_frame_known = false;

    TimePoint last_tick{};
    TimePoint next_tick{};
    TimePoint first_deferred_at{};
    uint32_t deferred_calls = 0u;
    bool deferring = false;
    bool initialized_clock = false;
    RichThreadPin rich_pin{};

    void reset(Duration interval) noexcept
    {
        tick_interval = (interval > Duration::zero()) ? interval : Duration::zero();
        last_tick = TimePoint{};
        next_tick = TimePoint{};
        first_deferred_at = TimePoint{};
        deferred_calls = 0u;
        deferring = false;
        initialized_clock = false;
        last_tick_frame = 0u;
        tick_frame_known = false;
        rich_pin.reset();
    }

    // How early a tick may run before `next_tick` in fixed mode (`game_tick = fixed`).
    // Script threads run once per game frame, and frame times jitter around the frame
    // interval. Without this slack, a frame that arrives a fraction of a millisecond
    // before `next_tick` is skipped, so with tick_hz equal to the frame rate (60 Hz at
    // 60 fps) roughly one frame in four got no tick. A quarter interval absorbs that
    // jitter but still lets a game running at 2x tick_hz tick only every other frame.
    // Disabled when `every_frame` is active so frame-mode ticks never drift `next_tick`.
    Duration early_slack() const noexcept
    {
        if (every_frame || tick_interval <= Duration::zero())
            return Duration::zero();
        return tick_interval / 4;
    }

    // game_tick = frame: a tick already ran in game frame `frame`.
    bool ticked_in_frame(uint32_t frame) const noexcept
    {
        return tick_frame_known && frame == last_tick_frame;
    }

    // Records the game frame a committed tick ran in.
    void note_tick_frame(uint32_t frame) noexcept
    {
        last_tick_frame = frame;
        tick_frame_known = true;
    }

    // Time-based due predicate shared by `evaluate` and the script-thread hook.
    bool is_due(TimePoint now) const noexcept
    {
        if (!initialized_clock || now >= next_tick)
            return true;
        return (next_tick - now) <= early_slack();
    }

    // game_tick = frame: let a qualifying candidate confirm on the next frame,
    // even when that frame is earlier than the first time-based deadline.
    bool is_frame_visit(TimePoint now, uintptr_t thread) const noexcept
    {
        if (!every_frame || !initialized_clock || thread == 0u)
            return false;
        if (!(thread == rich_pin.pinned && rich_pin.held(now, tick_interval)) &&
            !rich_pin.is_candidate(thread))
            return false;
        return now >= last_tick && (now - last_tick) >= kMinFrameGap;
    }

    ScriptTickDecision evaluate(TimePoint now,
                                bool vm_running,
                                bool has_ped_task,
                                bool has_obj_task) noexcept
    {
        return evaluate(now, vm_running, has_ped_task, has_obj_task, has_ped_task && has_obj_task);
    }

    ScriptTickDecision evaluate(TimePoint now,
                                bool vm_running,
                                bool has_ped_task,
                                bool has_obj_task,
                                bool has_veh_task,
                                bool frame_visit = false) noexcept
    {
        if (!initialized_clock) {
            last_tick = now;
            next_tick = now;
            initialized_clock = true;
        }

        if (!is_due(now)) {
            // Between time-based ticks only a frame visit of a still fully rich
            // pinned thread ticks; anything else waits without starting a deferral.
            if (!(frame_visit && vm_running && has_ped_task && has_obj_task && has_veh_task))
                return ScriptTickDecision::not_due;
        }

        if (vm_running && has_ped_task && has_obj_task && has_veh_task) {
            clear_deferral();
            return ScriptTickDecision::dispatch_rich;
        }

        if (!deferring) {
            deferring = true;
            first_deferred_at = now;
            deferred_calls = 1u;
        } else if (deferred_calls < std::numeric_limits<uint32_t>::max()) {
            ++deferred_calls;
        }

        Duration deferred_for = Duration::zero();
        if (now > first_deferred_at) {
            if (first_deferred_at < TimePoint{} &&
                now > TimePoint::max() + first_deferred_at.time_since_epoch()) {
                deferred_for = Duration::max();
            } else {
                deferred_for = now - first_deferred_at;
            }
        }

        if (vm_running && (has_ped_task || has_veh_task) && deferred_for >= ped_only_defer_wait) {
            clear_deferral();
            return ScriptTickDecision::dispatch_ped_only;
        }

        if (deferred_for >= fallback_defer_wait ||
            deferred_calls >= fallback_max_deferred_calls) {
            clear_deferral();
            return ScriptTickDecision::dispatch_fallback;
        }

        return ScriptTickDecision::defer;
    }

    // Records a completed dispatch at `now`, advances `last_tick` / `next_tick`
    // (on the fixed cadence, see below),
    // and returns the clamped frame delta in seconds `[0.001, 0.25]`.
    double commit_dispatch(TimePoint now) noexcept
    {
        double raw_dt = 0.0;
        if (initialized_clock && now > last_tick) {
            if (last_tick < TimePoint{} &&
                now > TimePoint::max() + last_tick.time_since_epoch()) {
                raw_dt = 0.25;
            } else {
                raw_dt = std::chrono::duration<double>(now - last_tick).count();
            }
        }
        const Duration step =
            (tick_interval > Duration::zero()) ? tick_interval : Duration::zero();
        // Keep a fixed cadence: while ticks land less than half an interval past
        // their deadline, the next deadline follows the previous one, not `now`,
        // so a late frame does not make the next (on-time) frame look early and
        // get skipped, and the average rate stays tick_hz. The next tick may not
        // become due sooner than half an interval after this one, so a late tick
        // is never followed by a catch-up burst. Further behind (low frame rate,
        // a hitch, deferral, the first tick), restart the cadence from `now`.
        const Duration half = step / 2;
        const bool on_cadence = !every_frame && initialized_clock && step > Duration::zero() &&
                                next_tick <= TimePoint::max() - step &&
                                now <= TimePoint::max() - step &&
                                now < next_tick + half;
        last_tick = now;
        if (on_cadence)
            next_tick = std::max(next_tick + step, now + half + early_slack());
        else
            next_tick = (now <= TimePoint::max() - step) ? (now + step) : TimePoint::max();
        initialized_clock = true;
        clear_deferral();
        return std::clamp(raw_dt, 0.001, 0.25);
    }

private:
    void clear_deferral() noexcept
    {
        deferring = false;
        first_deferred_at = TimePoint{};
        deferred_calls = 0u;
    }
};

} // namespace vise::core
