#pragma once

// std::atomic<std::shared_ptr<T>> where the standard library has it. libc++ does not, so
// the same operations are done there under a mutex; only the portable tests use libc++.

#include <atomic>
#include <memory>
#include <utility>

#if !defined(__cpp_lib_atomic_shared_ptr)
#include <mutex>
#endif

namespace vise {

#if defined(__cpp_lib_atomic_shared_ptr)

template <typename T>
using AtomicSharedPtr = std::atomic<std::shared_ptr<T>>;

#else

template <typename T>
class AtomicSharedPtr {
public:
    AtomicSharedPtr() = default;
    AtomicSharedPtr(const AtomicSharedPtr&) = delete;
    AtomicSharedPtr& operator=(const AtomicSharedPtr&) = delete;

    std::shared_ptr<T> load(std::memory_order = std::memory_order_seq_cst) const
    {
        std::lock_guard<std::mutex> guard(lock_);
        return value_;
    }

    // Takes the old value out, so it is destroyed after the lock is released.
    void store(std::shared_ptr<T> desired, std::memory_order = std::memory_order_seq_cst)
    {
        std::lock_guard<std::mutex> guard(lock_);
        value_.swap(desired);
    }

    bool compare_exchange_weak(std::shared_ptr<T>& expected, std::shared_ptr<T> desired,
                               std::memory_order, std::memory_order)
    {
        std::shared_ptr<T> previous;
        {
            std::lock_guard<std::mutex> guard(lock_);
            previous = value_;
            const bool same = previous.get() == expected.get() &&
                              !previous.owner_before(expected) && !expected.owner_before(previous);
            if (same) {
                value_.swap(desired);
                return true;
            }
        }
        expected = std::move(previous);
        return false;
    }

private:
    mutable std::mutex lock_;
    std::shared_ptr<T> value_;
};

#endif

} // namespace vise
