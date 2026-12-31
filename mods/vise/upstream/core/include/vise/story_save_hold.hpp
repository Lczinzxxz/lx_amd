#pragma once

#include <array>
#include <atomic>
#include <chrono>
#include <cstdint>
#include <mutex>

namespace vise::core {

// The three save forms have value-only arguments. Pending entries are kept
// separately so dropping an autosave cannot discard either story operation.
class StorySaveHold {
public:
    using Clock = std::chrono::steady_clock;
    static constexpr uint32_t unavailable = UINT32_MAX;

    void enable(uint32_t supported) noexcept
    {
        std::scoped_lock lock(mutex_);
        deadline_ = {};
        pending_ = {};
        supported_.store(supported, std::memory_order_release);
    }

    bool enabled() const noexcept
    {
        return supported_.load(std::memory_order_acquire) != 0;
    }

    uint32_t hold(uint32_t ms, Clock::time_point now = Clock::now()) noexcept
    {
        std::scoped_lock lock(mutex_);
        if (!supported_)
            return unavailable;
        deadline_ = now + std::chrono::milliseconds(ms);
        return (pending_[0].queued ? 1u : 0u) | (pending_[1].queued ? 2u : 0u) |
               (pending_[2].queued ? 4u : 0u);
    }

    bool intercept(unsigned index, Clock::time_point now = Clock::now()) noexcept
    {
        std::scoped_lock lock(mutex_);
        if (index >= pending_.size() || ((supported_ >> index) & 1u) == 0 || now >= deadline_)
            return false;
        auto& pending = pending_[index];
        pending = {true, {}, pending.generation + 1};
        return true;
    }

    void drop(uint32_t bits) noexcept
    {
        std::scoped_lock lock(mutex_);
        for (unsigned index = 0; index < pending_.size(); ++index) {
            if ((bits >> index) & 1u) {
                auto& pending = pending_[index];
                pending = {false, {}, pending.generation + 1};
            }
        }
    }

    template <class Replay>
    void tick(Replay&& replay, Clock::time_point now = Clock::now()) noexcept
    {
        for (unsigned index = 0; index < pending_.size(); ++index) {
            uint64_t generation = 0;
            {
                std::scoped_lock lock(mutex_);
                auto& pending = pending_[index];
                if (!pending.queued || now < deadline_)
                    continue;
                if (pending.retry_until == Clock::time_point{})
                    pending.retry_until = now + std::chrono::seconds(10);
                if (now >= pending.retry_until) {
                    pending.queued = false;
                    continue;
                }
                generation = pending.generation;
            }
            if (replay(index)) {
                std::scoped_lock lock(mutex_);
                auto& pending = pending_[index];
                if (pending.generation == generation)
                    pending.queued = false;
            }
        }
    }

private:
    struct Pending {
        bool queued = false;
        Clock::time_point retry_until{};
        uint64_t generation = 0;
    };

    mutable std::mutex mutex_;
    std::atomic<uint32_t> supported_{0};
    Clock::time_point deadline_{};
    std::array<Pending, 3> pending_{};
};

} // namespace vise::core
