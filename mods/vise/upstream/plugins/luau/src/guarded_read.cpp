#include "guarded_read.hpp"

#include <algorithm>
#include <cstring>
#if defined(__linux__)
#include <atomic>
#include <cerrno>
#endif

#if defined(_WIN32)
#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#ifndef NOMINMAX
#define NOMINMAX
#endif
#include <windows.h>
#elif defined(__linux__)
#include <fcntl.h>
#include <sys/syscall.h>
#include <sys/types.h>
#include <sys/uio.h>
#include <unistd.h>
#endif

namespace vise::luau {

#if defined(_WIN32) || defined(__linux__)

namespace {

// User-mode addresses data can live at. The first 64 KiB are never mapped on either
// platform, which also turns small integers mistaken for pointers into "nothing there".
constexpr std::uint64_t lowest_address = 0x10000u;
#if defined(_WIN32)
// The last 64 KiB of user space are never mapped either.
constexpr std::uint64_t highest_address = 0x00007FFFFFFEFFFFull;
#else
// Where Linux user space ends depends on the machine and the kernel (47 to 57 address
// bits). This only rules out what is user space on none of them; the kernel refuses the rest.
constexpr std::uint64_t highest_address = 0x00FFFFFFFFFFFFFFull;
#endif

// Copies up to `want` bytes starting at `cursor` and returns how many it copied: at least
// one, or zero when the first byte is not readable. It stops early at the end of the
// readable run it started in, so callers ask again for the rest.
#if defined(_WIN32)

// The kernel copies, so a hole, a page that goes away meanwhile and another thread's guard page all fail the read; the
// guard stays. Not VirtualQuery first: it goes through the region's pages up to its end, 2 ms for each GiB of heap.
std::size_t copy_some(std::uintptr_t cursor, char* out, std::size_t want) noexcept
{
    constexpr std::size_t page = 0x1000u;
    const std::size_t count = std::min(want, page - static_cast<std::size_t>(cursor & (page - 1u)));
    SIZE_T copied = 0u;
    if (!ReadProcessMemory(GetCurrentProcess(), reinterpret_cast<const void*>(cursor), out, count, &copied))
        return 0u;
    return copied;
}
#else
// Set once the kernel has refused process_vm_readv itself, so later reads go straight to
// the pipe.
std::atomic<bool> vm_read_refused{false};

// Copies `count` bytes, all within one page, through a pipe: write() makes the kernel take
// them from our memory, and it answers EFAULT, without a fault, when they are not readable.
bool copy_through_pipe(std::uintptr_t cursor, char* out, std::size_t count) noexcept
{
    int ends[2] = {-1, -1};
    if (pipe2(ends, O_CLOEXEC | O_NONBLOCK) != 0)
        return false;
    // An empty pipe takes a page in one write and gives it back in one read.
    // Invoke the kernel syscalls directly so ASan's write()/read() interceptors
    // do not report intentional page-sized probes of caller-supplied addresses.
    ssize_t moved = 0;
    do {
        moved = static_cast<ssize_t>(
            syscall(SYS_write, ends[1], reinterpret_cast<const void*>(cursor), count));
    } while (moved < 0 && errno == EINTR);
    bool whole = moved >= 0 && static_cast<std::size_t>(moved) == count;
    if (whole) {
        do {
            moved = static_cast<ssize_t>(syscall(SYS_read, ends[0], out, count));
        } while (moved < 0 && errno == EINTR);
        whole = moved >= 0 && static_cast<std::size_t>(moved) == count;
    }
    close(ends[0]);
    close(ends[1]);
    return whole;
}

std::size_t copy_some(std::uintptr_t cursor, char* out, std::size_t want) noexcept
{
    // One page at a time: the kernel copies a request whole or not at all, so a request that
    // crossed into an unmapped page would lose the readable bytes before it.
    constexpr std::size_t page = 0x1000u;
    const std::size_t count =
        std::min(want, page - static_cast<std::size_t>(cursor & (page - 1u)));
    if (!vm_read_refused.load(std::memory_order_relaxed)) {
        const iovec local{out, count};
        const iovec remote{reinterpret_cast<void*>(cursor), count};
        ssize_t copied = 0;
        do {
            copied = process_vm_readv(getpid(), &local, 1, &remote, 1, 0);
        } while (copied < 0 && errno == EINTR);
        if (copied >= 0)
            return static_cast<std::size_t>(copied) == count ? count : 0u;
        // Container, Flatpak and Steam runtime seccomp profiles refuse the call itself with
        // EPERM or ENOSYS. That says nothing about the memory, so ask another way. EFAULT
        // does not either (PengVIn port): it is also the answer for the card driver's
        // mappings, which hold game memory. Any other error is about these bytes.
        if (errno != EPERM && errno != ENOSYS && errno != EFAULT)
            return 0u;
        if (errno != EFAULT)
            vm_read_refused.store(true, std::memory_order_relaxed);
    }
    return copy_through_pipe(cursor, out, count) ? count : 0u;
}
#endif

} // namespace

CStringRead read_c_string(std::uint64_t address, char* out, std::size_t capacity) noexcept
{
    if (!out || capacity == 0u || address < lowest_address || address > highest_address)
        return {};

    auto cursor = static_cast<std::uintptr_t>(address);
    std::size_t total = 0;
    while (total < capacity) {
        if (static_cast<std::uint64_t>(cursor) > highest_address)
            return {};
        const std::uint64_t remaining_va =
            highest_address - static_cast<std::uint64_t>(cursor) + 1u;
        const std::size_t want = static_cast<std::size_t>(
            std::min<std::uint64_t>(capacity - total, remaining_va));
        const std::size_t count = copy_some(cursor, out + total, want);
        if (count == 0u)
            return {};
        if (const void* end = std::memchr(out + total, 0, count))
            return {true, static_cast<std::size_t>(static_cast<const char*>(end) - out)};
        total += count;
        cursor += count;
    }
    return {true, capacity};
}

bool read_bytes(std::uint64_t address, void* out, std::size_t size) noexcept
{
    if (!out || size == 0u || address < lowest_address || address > highest_address ||
        size > highest_address - address + 1u) {
        return false;
    }

    auto cursor = static_cast<std::uintptr_t>(address);
    auto* to = static_cast<char*>(out);
    std::size_t total = 0;
    while (total < size) {
        const std::size_t count = copy_some(cursor, to + total, size - total);
        if (count == 0u)
            return false;
        total += count;
        cursor += count;
    }
    return true;
}

#else

CStringRead read_c_string(std::uint64_t, char*, std::size_t) noexcept
{
    return {};
}

bool read_bytes(std::uint64_t, void*, std::size_t) noexcept
{
    return false;
}

#endif

} // namespace vise::luau
