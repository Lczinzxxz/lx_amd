#pragma once

#include <atomic>
#include <chrono>
#include <condition_variable>
#include <functional>
#include <mutex>
#include <utility>

namespace vise::core {

// One plugin worker submits work. The frame hook claims it under the same
// lock used by timeout and shutdown, then runs it without the lock held.
class ScriptReload {
public:
    void start()
    {
        std::lock_guard lock(mutex_);
        stopping_ = false;
    }

    void stop()
    {
        std::lock_guard lock(mutex_);
        stopping_ = true;
        cancel_pending();
    }

    bool pending() const noexcept { return pending_.load(std::memory_order_acquire); }

    bool submit(std::function<void()> work, std::chrono::milliseconds timeout)
    {
        std::unique_lock lock(mutex_);
        if (stopping_)
            return false;
        work_ = std::move(work);
        done_ = false;
        ran_ = false;
        pending_.store(true, std::memory_order_release);
        if (!cv_.wait_for(lock, timeout, [&] { return done_; })) {
            // A claimed callback owns references to the worker's manager.
            // Wait for completion only if it has already started.
            cancel_pending();
            cv_.wait(lock, [&] { return done_; });
        }
        return ran_;
    }

    template<class Dispatch>
    void dispatch(Dispatch dispatch_work)
    {
        std::function<void()> work;
        {
            std::lock_guard lock(mutex_);
            if (!pending())
                return;
            work = std::move(work_);
            pending_.store(false, std::memory_order_release);
        }
        bool ran = false;
        try {
            ran = dispatch_work(work);
        } catch (...) {
            // Always release the worker, including on a failed script tick.
        }
        std::lock_guard lock(mutex_);
        ran_ = ran;
        done_ = true;
        cv_.notify_one();
    }

private:
    void cancel_pending()
    {
        if (pending_.exchange(false, std::memory_order_acq_rel)) {
            work_ = {};
            done_ = true;
            cv_.notify_one();
        }
    }

    std::atomic<bool> pending_{false};
    std::mutex mutex_;
    std::condition_variable cv_;
    std::function<void()> work_;
    bool stopping_ = false;
    bool done_ = false;
    bool ran_ = false;
};

} // namespace vise::core
