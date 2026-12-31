#pragma once

#include <algorithm>
#include <atomic>
#include <chrono>
#include <condition_variable>
#include <cstddef>
#include <mutex>
#include <system_error>
#include <thread>
#include <vector>

namespace vise_textures {

// Holds a thread until open() or until the time is up. The game opens its texture
// pools a few seconds after it starts; the files in mods/textures must be read by then.
class StartGate {
public:
    void close() {
        std::lock_guard<std::mutex> lock(mx_);
        open_.store(false, std::memory_order_release);
    }
    void open() {
        {
            std::lock_guard<std::mutex> lock(mx_);
            open_.store(true, std::memory_order_release);
        }
        cv_.notify_all();
    }
    [[nodiscard]] bool is_open() const noexcept { return open_.load(std::memory_order_acquire); }
    // True once open. False when `limit` passed first.
    bool wait(std::chrono::milliseconds limit) {
        if (is_open()) {
            return true;
        }
        std::unique_lock<std::mutex> lock(mx_);
        return cv_.wait_for(lock, limit, [this] { return is_open(); });
    }

private:
    std::mutex mx_;
    std::condition_variable cv_;
    std::atomic<bool> open_{false};
};

// Calls fn(0) ... fn(count - 1), each once, on up to `threads` threads (the caller is
// one of them) and returns when all are done. fn must not throw. Fewer threads are
// used when the system does not give out more.
template <typename Fn>
void for_each_index(std::size_t count, std::size_t threads, Fn&& fn) {
    std::atomic<std::size_t> next{0};
    const auto run = [&] {
        for (std::size_t i = next.fetch_add(1); i < count; i = next.fetch_add(1)) {
            fn(i);
        }
    };
    const std::size_t helpers = (std::min)(count, (std::max)(threads, std::size_t{1}));
    std::vector<std::thread> pool;
    try {
        pool.reserve(helpers);
        for (std::size_t i = 1; i < helpers; ++i) {
            pool.emplace_back(run);
        }
    } catch (...) {
        // The threads that did start, and this one, do the work.
    }
    run();
    for (std::thread& t : pool) {
        t.join();
    }
}

}  // namespace vise_textures
