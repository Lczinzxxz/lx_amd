#pragma once

#include <atomic>
#include <chrono>
#include <cstdint>

namespace vise::core {

// Owned by the plugin worker. Hook entries are recorded before any context
// gate, including visits that cannot dispatch plugins yet.
class ScriptHookWatchdog {
public:
    using Clock = std::chrono::steady_clock;
    static constexpr auto grace_period = std::chrono::seconds(20);

    static constexpr const char* fallback_warning =
        "script-thread hook installed but never entered after 20s; starting fallback worker tick loop";

    enum class Decision { waiting, start_fallback, fallback_running, retired };

    ScriptHookWatchdog(const std::atomic<uint64_t>& hook_entries,
                       Clock::time_point installed_at) noexcept
        : hook_entries_(hook_entries), deadline_(installed_at + grace_period) {}

    bool hook_entered() const noexcept
    {
        return hook_entries_.load(std::memory_order_relaxed) != 0u;
    }

    Clock::time_point next_check() const noexcept
    {
        return started_ || hook_entered() ? Clock::time_point::max() : deadline_;
    }

    Decision poll(Clock::time_point now) noexcept
    {
        if (hook_entered())
            return Decision::retired;
        if (started_)
            return Decision::fallback_running;
        if (now < deadline_)
            return Decision::waiting;
        started_ = true;
        return Decision::start_fallback;
    }

    // Share the inline hook's non-blocking dispatch lock. A hook entering
    // during a fallback tick skips that dispatch, and later visits take over.
    template <typename Tick>
    void dispatch_if_unentered(std::atomic_flag& dispatch_lock, Tick tick) const
    {
        if (!started_ || hook_entered() || dispatch_lock.test_and_set(std::memory_order_acquire))
            return;
        struct Unlock {
            std::atomic_flag& lock;
            ~Unlock() { lock.clear(std::memory_order_release); }
        } unlock{dispatch_lock};
        if (!hook_entered())
            tick();
    }

private:
    const std::atomic<uint64_t>& hook_entries_;
    Clock::time_point deadline_;
    bool started_ = false;
};

} // namespace vise::core
