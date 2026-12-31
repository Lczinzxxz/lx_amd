#include "hook_memory.hpp"

#if VISE_NEAR_HOOK_WIN64

#include <tlhelp32.h>

#include <algorithm>
#include <iterator>

namespace vise::core::hook_memory {

namespace {

// The core and the VFS ASI can patch concurrently. They must acquire the same
// process-specific mutex before either suspends threads.
HANDLE open_patch_lock(DWORD pid) noexcept
{
    wchar_t name[] = L"Local\\VISE.HookPatch.00000000";
    constexpr wchar_t hex[] = L"0123456789ABCDEF";
    for (std::size_t i = std::size(name) - 2u; pid != 0u; --i, pid >>= 4u)
        name[i] = hex[pid & 0xFu];
    return CreateMutexW(nullptr, FALSE, name);
}

// How long a patch waits for another one to finish. A pass waits for every
// thread's suspension to take effect, which on a busy machine or with a
// game's hundreds of threads can take longer than 100 ms, and the waiting
// thread is suspended by that pass too, so a short wait runs out before it
// can take its turn. Still bounded: a pass that never ends fails the patch instead of
// stalling the thread that asked for it.
constexpr DWORD patch_lock_wait_ms = 2000u;

} // namespace

// false: a thread could not be listed or suspended; none is left suspended.
bool OtherThreadsSuspended::suspend() noexcept
{
    const DWORD pid = GetCurrentProcessId();
    const DWORD self = GetCurrentThreadId();
    lock_ = open_patch_lock(pid);
    if (lock_ == nullptr)
        return false;
    const DWORD wait = WaitForSingleObject(lock_, patch_lock_wait_ms);
    if (wait != WAIT_OBJECT_0 && wait != WAIT_ABANDONED) {
        (void)CloseHandle(lock_);
        lock_ = nullptr;
        return false;
    }

    // Repeat the snapshot after suspensions take effect to include threads
    // created by game threads while the first snapshot was being processed.
    for (int pass = 0; pass < 8; ++pass) {
        const std::size_t previous_count = count_;
        HANDLE snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0);
        if (snapshot == INVALID_HANDLE_VALUE)
            break;

        THREADENTRY32 entry{};
        entry.dwSize = sizeof(entry);
        bool listed = Thread32First(snapshot, &entry) != FALSE;
        while (listed) {
            if (entry.th32OwnerProcessID == pid && entry.th32ThreadID != self) {
                const auto end = threads_.begin() + static_cast<std::ptrdiff_t>(count_);
                const auto known = std::find_if(threads_.begin(), end, [&](const SuspendedThread& thread) {
                    return thread.id == entry.th32ThreadID;
                });
                const auto skip_end =
                    skipped_ids_.begin() + static_cast<std::ptrdiff_t>(skipped_count_);
                const bool skipped =
                    std::find(skipped_ids_.begin(), skip_end, entry.th32ThreadID) != skip_end;
                if (known == end && !skipped &&
                    (count_ == threads_.size() || !suspend_one(pid, entry.th32ThreadID))) {
                    listed = false;
                    break;
                }
            }
            entry.dwSize = sizeof(entry);
            SetLastError(ERROR_SUCCESS);
            if (!Thread32Next(snapshot, &entry)) {
                listed = GetLastError() == ERROR_NO_MORE_FILES;
                break;
            }
        }
        (void)CloseHandle(snapshot);
        if (!listed)
            break;
        if (count_ == previous_count)
            return true;
    }

    resume();
    return false;
}

// Whether a suspended thread's next instruction lies in (lo, hi): inside
// the bytes about to change, past their first. GetThreadContext also waits
// for the suspension to take effect. A thread whose place can't be read
// counts as inside, unless it has exited.
bool OtherThreadsSuspended::any_inside(std::uintptr_t lo, std::uintptr_t hi) const noexcept
{
    for (std::size_t i = 0; i < count_; ++i) {
        CONTEXT context{};
        context.ContextFlags = CONTEXT_CONTROL;
        if (!GetThreadContext(threads_[i].handle, &context)) {
            if (WaitForSingleObject(threads_[i].handle, 0) == WAIT_OBJECT_0)
                continue;
            return true;
        }
        const auto rip = static_cast<std::uintptr_t>(context.Rip);
        if (rip > lo && rip < hi)
            return true;
    }
    return false;
}

void OtherThreadsSuspended::resume() noexcept
{
    for (std::size_t i = 0; i < count_; ++i) {
        (void)ResumeThread(threads_[i].handle);
        (void)CloseHandle(threads_[i].handle);
    }
    count_ = 0;
    skipped_count_ = 0;
    if (lock_ != nullptr) {
        (void)ReleaseMutex(lock_);
        (void)CloseHandle(lock_);
        lock_ = nullptr;
    }
}

// Suspends one of this process's threads and records it. True also when
// the thread has exited since the snapshot; false when a live thread could
// not be suspended, so the patch must not go in.
bool OtherThreadsSuspended::suspend_one(DWORD pid, DWORD id) noexcept
{
    HANDLE thread = OpenThread(SYNCHRONIZE | THREAD_SUSPEND_RESUME | THREAD_GET_CONTEXT |
                                   THREAD_QUERY_LIMITED_INFORMATION,
                               FALSE, id);
    if (thread == nullptr) {
        const DWORD err = GetLastError();
        if (err == ERROR_INVALID_PARAMETER)
            return true; // no thread has this id now
        if (err == ERROR_ACCESS_DENIED) {
            // Elevated/SYSTEM-injected helper threads (e.g. Windhawk) reject
            // OpenThread from a standard user process; skip them like MinHook.
            if (skipped_count_ < skipped_ids_.size())
                skipped_ids_[skipped_count_++] = id;
            return true;
        }
        return false;
    }
    const DWORD owner = GetProcessIdOfThread(thread);
    if (owner != pid) {
        // Another process's thread reusing the id means ours has exited;
        // 0 means the owner is unknown, so it can't be skipped safely.
        (void)CloseHandle(thread);
        return owner != 0u;
    }
    if (SuspendThread(thread) != static_cast<DWORD>(-1)) {
        threads_[count_++] = {id, thread};
        CONTEXT context{};
        context.ContextFlags = CONTEXT_CONTROL;
        return GetThreadContext(thread, &context) != 0 ||
               WaitForSingleObject(thread, 0) == WAIT_OBJECT_0;
    }
    const bool exited = WaitForSingleObject(thread, 0) == WAIT_OBJECT_0;
    (void)CloseHandle(thread);
    return exited;
}

} // namespace vise::core::hook_memory

#endif
