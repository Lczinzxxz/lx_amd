#pragma once

#include <chrono>
#include <future>
#include <memory>
#include <mutex>

namespace vise_vfs {

// Covers adapter-owned users only. Native resolver users require an engine
// barrier before publication and a separate drain before device destruction.
class ProviderSession {
public:
    struct LeaseToken {
        std::promise<void> released;
        ~LeaseToken() { released.set_value(); }
    };
    using Lease = std::shared_ptr<const LeaseToken>;

    bool begin_publication() {
        std::lock_guard lock(mutex_);
        if (state_ != State::idle) return false;
        auto token = std::make_shared<LeaseToken>();
        drained_ = token->released.get_future().share();
        token_ = std::move(token);
        state_ = State::publishing;
        return true;
    }

    // Called after the publisher returns, including its final path setup.
    void finish_publication(bool success) {
        std::lock_guard lock(mutex_);
        if (state_ != State::publishing) return;
        state_ = success && !stopping_ ? State::active : State::draining;
        if (state_ == State::draining) token_.reset();
    }

    // Acquire before selecting the provider. Keep a copy through stream close.
    Lease acquire() const {
        std::lock_guard lock(mutex_);
        return state_ == State::active ? token_ : nullptr;
    }

    void stop_acquisitions() {
        std::lock_guard lock(mutex_);
        stopping_ = true;
        if (state_ != State::publishing) {
            state_ = State::draining;
            token_.reset();
        }
    }

    bool adapter_drained() const {
        return wait_for_adapter_drain(std::chrono::milliseconds::zero());
    }

    // A timeout leaves the provider owned. Never wait while holding a mount lock.
    bool wait_for_adapter_drain(std::chrono::milliseconds timeout) const {
        std::shared_future<void> completion;
        {
            std::lock_guard lock(mutex_);
            if (!stopping_ && state_ != State::draining) return false;
            completion = drained_;
        }
        return !completion.valid() || completion.wait_for(timeout) == std::future_status::ready;
    }

private:
    enum class State { idle, publishing, active, draining };
    mutable std::mutex mutex_;
    State state_ = State::idle;
    bool stopping_ = false;
    Lease token_;
    std::shared_future<void> drained_;
};

} // namespace vise_vfs
