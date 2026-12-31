#pragma once

#include <vise/near_hook.hpp>

#include <array>
#include <atomic>
#include <cstddef>
#include <cstdint>
#include <span>

#if VISE_NEAR_HOOK_WIN64
#  ifndef WIN32_LEAN_AND_MEAN
#    define WIN32_LEAN_AND_MEAN
#  endif
#  ifndef NOMINMAX
#    define NOMINMAX
#  endif
#  include <windows.h>

namespace vise::core::hook_memory {

constexpr std::size_t block_size = 4096u;
constexpr int patch_attempts = 50;

enum class SwapStatus {
    ok,
    protect_failed,
    changed,
    restore_protect_failed,
    flush_failed,
};

struct SwapResult {
    SwapStatus status = SwapStatus::ok;
    bool committed = false;
};

constexpr std::size_t no_difference = static_cast<std::size_t>(-1);

struct PatchResult {
    const char* error = nullptr;
    bool committed = false;
    // Where the expected bytes first differed, when that stopped the patch.
    std::size_t differs_at = no_difference;

    bool ok() const noexcept { return error == nullptr; }
};

void* alloc_near(std::uintptr_t target, std::size_t size = block_size) noexcept;
void write_abs_jmp64(uint8_t* dst, std::uintptr_t address) noexcept;
uint64_t read_code_word(std::uintptr_t word_addr) noexcept;
SwapResult swap_code_word(std::uintptr_t word_addr, uint64_t expected, uint64_t desired) noexcept;

bool rel32(std::uintptr_t end, std::uintptr_t target, int32_t& out) noexcept;
std::uintptr_t rel32_target(std::uintptr_t end, const uint8_t* operand) noexcept;

class ExecutableBlock {
public:
    explicit ExecutableBlock(std::uintptr_t address, std::size_t size = block_size) noexcept
        : data_(address != 0u ? alloc_near(address, size) : nullptr) {}
    ~ExecutableBlock() noexcept;
    ExecutableBlock(const ExecutableBlock&) = delete;
    ExecutableBlock& operator=(const ExecutableBlock&) = delete;

    uint8_t* data() const noexcept { return static_cast<uint8_t*>(data_); }
    // Makes the first `length` bytes executable; the rest stays writable.
    bool make_executable(std::size_t length = block_size) const noexcept;
    // Keep the block mapped for any threads still on their way through it.
    void retain() noexcept { data_ = nullptr; }

private:
    void* data_;
};

// Checks all expected bytes while suspended, then writes the replacement at
// offset with one aligned 8-byte compare-exchange. A split rel32 takes two
// exchanges and is atomic only with respect to the suspended threads.
// Publishes the original or trampoline before making the patch live. If
// restoring page protection or flushing the instruction cache fails after
// commit, leaves the published value intact and returns committed=true.
PatchResult patch_code(uint8_t* site, std::span<const uint8_t> expected, std::size_t offset,
                       std::span<const uint8_t> replacement, std::atomic<void*>* published = nullptr,
                       void* value = nullptr) noexcept;

// The handles live in a fixed array so patching never allocates or takes a
// lock while another thread is suspended. Suspension passes take turns: the
// one lock is taken before any thread is suspended and released after all
// are resumed, so two patching threads never suspend each other.
class OtherThreadsSuspended {
public:
    OtherThreadsSuspended() noexcept = default;
    ~OtherThreadsSuspended() noexcept { resume(); }
    OtherThreadsSuspended(const OtherThreadsSuspended&) = delete;
    OtherThreadsSuspended& operator=(const OtherThreadsSuspended&) = delete;

    bool suspend() noexcept;
    bool any_inside(std::uintptr_t lo, std::uintptr_t hi) const noexcept;
    void resume() noexcept;
    std::size_t skipped_access_denied() const noexcept { return skipped_count_; }
    DWORD first_skipped_tid() const noexcept { return skipped_count_ ? skipped_ids_[0] : 0u; }

private:
    bool suspend_one(DWORD pid, DWORD id) noexcept;

    struct SuspendedThread {
        DWORD id;
        HANDLE handle;
    };
    std::array<SuspendedThread, 2048> threads_{};
    std::size_t count_ = 0;
    // Threads injected by elevated/SYSTEM hooks (e.g. Windhawk) return
    // ERROR_ACCESS_DENIED from OpenThread; remember them across passes so we
    // never re-probe them or abort hooking non-elevated game threads (#433).
    std::array<DWORD, 128> skipped_ids_{};
    std::size_t skipped_count_ = 0;
    HANDLE lock_ = nullptr;
};

// Shared native-relay import-pointer hook queue used by EntryHook and GameUiHook.
// While arm_native_relays() has not run yet, pointer swaps are queued in install
// order so LMB's startup integrity checks see unmodified code and IAT pointers.
using NativeRelayPrepareFn = bool (*)(void* effective_target, void* user) noexcept;
using NativeRelayRollbackFn = void (*)(void* user) noexcept;

bool install_native_relay_hook(void** slot, void* current_target, void* stub,
                               NativeRelayPrepareFn prepare,
                               NativeRelayRollbackFn rollback,
                               void* user, void** out_chained_target) noexcept;
bool remove_native_relay_hook(void** slot, void* stub, void* chained_target) noexcept;

} // namespace vise::core::hook_memory

#endif
