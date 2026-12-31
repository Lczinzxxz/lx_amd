#pragma once

#include <array>
#include <atomic>
#include <cstddef>
#include <cstdint>
#include <limits>

#if defined(_WIN32)
#  ifndef WIN32_LEAN_AND_MEAN
#    define WIN32_LEAN_AND_MEAN
#  endif
#  ifndef NOMINMAX
#    define NOMINMAX
#  endif
#  include <Windows.h>
#else
#  include <mutex>
#  include <shared_mutex>
#endif

namespace vise_vfs {

// What the OS says about the region holding an address: readable means
// committed with no guard or no-access protection; [base, end) is the run of
// pages sharing that state.
struct RegionAnswer {
    bool readable = false;
    uintptr_t base = 0u;
    uintptr_t end = 0u;
};

// Remembers regions found readable. VirtualQuery walks the page tables to
// size a region, which in a block of a gigabyte (a game heap, the game image)
// takes milliseconds; the stream detour reads a few words for each of the
// thousands of files the game registers at startup, and asking for each read
// held the first loading screen back for minutes. A remembered region is asked
// about again after kRecheckMs. The reads stay guarded (SEH), and a read that
// faults should call forget().
class ReadableRegions {
public:
    static constexpr std::size_t kCapacity = 16u;
    static constexpr uint64_t kRecheckMs = 10000u;

    // query(addr) -> RegionAnswer is called outside the lock, and only when no
    // remembered region holds [addr, addr + bytes).
    template <typename Query>
    bool check(uintptr_t addr, std::size_t bytes, uint64_t now_ms, Query&& query) noexcept {
        if (addr == 0u || bytes == 0u || addr > std::numeric_limits<uintptr_t>::max() - bytes) {
            return false;
        }
        const uintptr_t end = addr + bytes;
        const uint64_t ep = epoch_.load(std::memory_order_acquire);

        TlsCache& tls = tls_cache();
        if (tls.instance_id == instance_id_ && tls.epoch == ep) {
            for (const Entry& entry : tls.entries) {
                if (entry.end != 0u && addr >= entry.base && end <= entry.end &&
                    now_ms - entry.checked_ms < kRecheckMs) {
                    return true;
                }
            }
        }

        {
            SharedLock lock(lock_);
            for (const Entry& entry : entries_) {
                if (entry.end != 0u && addr >= entry.base && end <= entry.end &&
                    now_ms - entry.checked_ms < kRecheckMs) {
                    remember_tls(tls, instance_id_, ep, entry);
                    return true;
                }
            }
        }

        const RegionAnswer answer = query(addr);
        if (!answer.readable || addr < answer.base || end > answer.end) {
            return false;
        }

        const Entry fresh{answer.base, answer.end, now_ms};
        {
            ExclusiveLock lock(lock_);
            entries_[next_] = fresh;
            next_ = (next_ + 1u) % kCapacity;
            if (epoch_.load(std::memory_order_acquire) == ep) {
                remember_tls(tls, instance_id_, ep, fresh);
            }
        }
        return true;
    }

    void forget() noexcept {
        ExclusiveLock lock(lock_);
        entries_ = {};
        next_ = 0u;
        epoch_.fetch_add(1u, std::memory_order_acq_rel);
    }

private:
    static constexpr std::size_t kTlsCapacity = 4u;

    struct Entry {
        uintptr_t base = 0u;
        uintptr_t end = 0u;
        uint64_t checked_ms = 0u;
    };

    struct TlsCache {
        uint64_t instance_id = 0u;
        uint64_t epoch = 0u;
        std::size_t next = 0u;
        std::array<Entry, kTlsCapacity> entries{};
    };

    static uint64_t allocate_instance_id() noexcept {
        static std::atomic<uint64_t> counter{0u};
        return counter.fetch_add(1u, std::memory_order_relaxed) + 1u;
    }

    static TlsCache& tls_cache() noexcept {
        thread_local TlsCache cache{};
        return cache;
    }

    static void remember_tls(TlsCache& tls, uint64_t instance_id, uint64_t epoch,
                             const Entry& entry) noexcept {
        if (tls.instance_id != instance_id || tls.epoch != epoch) {
            tls.instance_id = instance_id;
            tls.epoch = epoch;
            tls.next = 0u;
            tls.entries = {};
        }
        tls.entries[tls.next] = entry;
        tls.next = (tls.next + 1u) % kTlsCapacity;
    }

#if defined(_WIN32)
    struct SharedLock {
        explicit SharedLock(SRWLOCK& lock) noexcept : lock_(lock) {
            AcquireSRWLockShared(&lock_);
        }
        ~SharedLock() noexcept { ReleaseSRWLockShared(&lock_); }
        SharedLock(const SharedLock&) = delete;
        SharedLock& operator=(const SharedLock&) = delete;
        SRWLOCK& lock_;
    };
    struct ExclusiveLock {
        explicit ExclusiveLock(SRWLOCK& lock) noexcept : lock_(lock) {
            AcquireSRWLockExclusive(&lock_);
        }
        ~ExclusiveLock() noexcept { ReleaseSRWLockExclusive(&lock_); }
        ExclusiveLock(const ExclusiveLock&) = delete;
        ExclusiveLock& operator=(const ExclusiveLock&) = delete;
        SRWLOCK& lock_;
    };
    SRWLOCK lock_ = SRWLOCK_INIT;
#else
    using SharedLock = std::shared_lock<std::shared_mutex>;
    using ExclusiveLock = std::unique_lock<std::shared_mutex>;
    std::shared_mutex lock_{};
#endif

    uint64_t instance_id_ = allocate_instance_id();
    std::atomic<uint64_t> epoch_{1u};
    std::array<Entry, kCapacity> entries_{};
    std::size_t next_ = 0u;
};

} // namespace vise_vfs
