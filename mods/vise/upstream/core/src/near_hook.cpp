#include <vise/near_hook.hpp>

#include "hook_memory.hpp"

#include <algorithm>
#include <cstring>
#include <limits>
#include <string_view>

namespace vise::core {
namespace {

void set_error(std::string* out_error, std::string_view message)
{
    if (out_error != nullptr)
        out_error->assign(message);
}

#if VISE_NEAR_HOOK_WIN64

using namespace hook_memory;

constexpr std::size_t stub_offset = 0u;
constexpr std::size_t trampoline_offset = 32u;

#endif // VISE_NEAR_HOOK_WIN64

} // namespace

NearHook::~NearHook() noexcept
{
    (void)uninstall();
}

bool NearHook::install(void* target,
                       void* detour,
                       void* context,
                       std::span<const uint8_t> expected_prologue,
                       std::size_t move_len,
                       std::string* out_error,
                       std::atomic<void*>* out_trampoline)
{
    if (out_error != nullptr)
        out_error->clear();

    if (installed_) {
        set_error(out_error, "near hook is already installed");
        return false;
    }
    if (target == nullptr) {
        set_error(out_error, "near hook target must not be null");
        return false;
    }
    if (detour == nullptr) {
        set_error(out_error, "near hook detour must not be null");
        return false;
    }
    if (target == detour) {
        set_error(out_error, "near hook target and detour must not be the same address");
        return false;
    }
    if (move_len < min_move_len || move_len > max_move_len) {
        set_error(out_error, "near hook move_len must be between 5 and 16 bytes");
        return false;
    }
    if (expected_prologue.size() < move_len || expected_prologue.size() > 64u) {
        set_error(out_error, "near hook expected_prologue must be move_len to 64 bytes");
        return false;
    }
    const auto target_addr = reinterpret_cast<std::uintptr_t>(target);
    const auto detour_addr = reinterpret_cast<std::uintptr_t>(detour);
    if (target_addr > std::numeric_limits<std::uintptr_t>::max() - expected_prologue.size()) {
        set_error(out_error, "near hook target range overflows address space");
        return false;
    }
    if (detour_addr > target_addr && detour_addr < target_addr + patch_len) {
        set_error(out_error, "near hook detour must not overlap target patch range");
        return false;
    }
    const std::uintptr_t word_addr = target_addr & ~static_cast<std::uintptr_t>(7u);
    const std::size_t word_offset = target_addr - word_addr;
    if (word_offset + patch_len > 8u) {
        set_error(out_error, "near hook target's first 5 bytes must lie within one aligned 8-byte word");
        return false;
    }

#if VISE_NEAR_HOOK_WIN64

    // One snapshot: the patched word, read in one access, then the expected
    // bytes. The trampoline and the compare-exchange both come from it, so a
    // change made after it can't slip into either.
    const auto* target_bytes = static_cast<const uint8_t*>(target);
    const uint64_t original_word = read_code_word(word_addr);
    std::array<uint8_t, 64> snapshot{};
    std::memcpy(snapshot.data(), target_bytes, expected_prologue.size());
    uint8_t word_bytes[8];
    std::memcpy(word_bytes, &original_word, sizeof(word_bytes));
    if (std::memcmp(word_bytes + word_offset, snapshot.data(),
                    std::min<std::size_t>(8u - word_offset, expected_prologue.size())) != 0) {
        set_error(out_error, "near hook target changed while it was being read");
        return false;
    }
    if (std::memcmp(snapshot.data(), expected_prologue.data(), expected_prologue.size()) != 0) {
        set_error(out_error, "near hook target prologue does not match expected bytes");
        return false;
    }

    ExecutableBlock block(target_addr);
    auto* block_bytes = block.data();
    if (block_bytes == nullptr) {
        set_error(out_error, "no free memory within 2 GB of the near hook target");
        return false;
    }
    const auto stub_addr = reinterpret_cast<std::uintptr_t>(block_bytes + stub_offset);
    int32_t disp32 = 0;
    if (!rel32(target_addr + patch_len, stub_addr, disp32)) {
        set_error(out_error, "near hook stub is out of rel32 range");
        return false;
    }

    // Stub: mov rdx, context ; jmp [rip+0] -> detour
    uint8_t* stub = block_bytes + stub_offset;
    stub[0] = 0x48u;
    stub[1] = 0xBAu;
    const uint64_t ctx64 = static_cast<uint64_t>(reinterpret_cast<std::uintptr_t>(context));
    std::memcpy(stub + 2u, &ctx64, sizeof(ctx64));
    write_abs_jmp64(stub + 10u, reinterpret_cast<std::uintptr_t>(detour));

    // Trampoline: the moved instructions, then jmp [rip+0] -> target + move_len
    uint8_t* tramp = block_bytes + trampoline_offset;
    std::memcpy(tramp, snapshot.data(), move_len);
    write_abs_jmp64(tramp + move_len, target_addr + move_len);

    if (!block.make_executable()) {
        set_error(out_error, "could not make the near hook stub executable");
        return false;
    }

    word_bytes[word_offset] = 0xE9u; // jmp rel32
    std::memcpy(word_bytes + word_offset + 1u, &disp32, sizeof(disp32));
    uint64_t patched_word = 0;
    std::memcpy(&patched_word, word_bytes, sizeof(patched_word));

    // Patch with every other thread suspended and none stopped inside the 5
    // bytes; the expected bytes are checked again there, so another writer
    // (suspended with the rest) can't have changed them since the snapshot.
    std::string_view failure = "a thread stayed inside the near hook target's first 5 bytes";
    bool patched = false;
    bool committed = false;
    for (int attempt = 0; attempt < patch_attempts; ++attempt) {
        OtherThreadsSuspended others;
        if (!others.suspend()) {
            failure = "the process's threads could not be suspended for the patch";
            break;
        }
        if (others.any_inside(target_addr, target_addr + patch_len)) {
            others.resume();
            Sleep(1);
            continue;
        }
        if (std::memcmp(target_bytes, snapshot.data(), expected_prologue.size()) != 0) {
            failure = "near hook target changed while it was being patched";
            break;
        }
        void* const previous_trampoline =
            out_trampoline != nullptr ? out_trampoline->load(std::memory_order_acquire) : nullptr;
        if (out_trampoline != nullptr)
            out_trampoline->store(tramp, std::memory_order_release);
        const SwapResult swap = swap_code_word(word_addr, original_word, patched_word);
        committed = swap.committed;
        if (!committed && out_trampoline != nullptr)
            out_trampoline->store(previous_trampoline, std::memory_order_release);
        switch (swap.status) {
        case SwapStatus::ok:
            patched = true;
            break;
        case SwapStatus::protect_failed:
            failure = "near hook target could not be made writable";
            break;
        case SwapStatus::changed:
            failure = "near hook target changed while it was being patched";
            break;
        case SwapStatus::restore_protect_failed:
            failure = committed
                          ? "near hook is installed, but its page protection could not be restored"
                          : "near hook target changed and page protection could not be restored";
            break;
        case SwapStatus::flush_failed:
            failure = "near hook is installed, but the instruction cache could not be flushed";
            break;
        }
        break;
    }
    if (!committed) {
        set_error(out_error, failure);
        return false;
    }

    block.retain();
    target_ = target;
    block_ = block_bytes;
    trampoline_ = tramp;
    original_word_ = original_word;
    patched_word_ = patched_word;
    installed_ = true;
    if (!patched)
        set_error(out_error, failure);
    return true;
#else
    (void)context;
    (void)out_trampoline;
    set_error(out_error, "near hook is only supported on Windows x64");
    return false;
#endif
}

bool NearHook::uninstall() noexcept
{
    if (!installed_ || target_ == nullptr)
        return false;

#if VISE_NEAR_HOOK_WIN64
    // Restores only this hook's 5 bytes, as long as they still hold its jump,
    // and keeps what another writer put in the rest of the word.
    const auto target_addr = reinterpret_cast<std::uintptr_t>(target_);
    const std::uintptr_t word_addr = target_addr & ~static_cast<std::uintptr_t>(7u);
    const std::size_t word_offset = target_addr - word_addr;
    uint8_t ours[8];
    uint8_t original[8];
    std::memcpy(ours, &patched_word_, sizeof(ours));
    std::memcpy(original, &original_word_, sizeof(original));
    bool committed = false;
    for (int attempt = 0; attempt < 8 && !committed; ++attempt) {
        const uint64_t current = read_code_word(word_addr);
        uint8_t bytes[8];
        std::memcpy(bytes, &current, sizeof(bytes));
        if (std::memcmp(bytes + word_offset, ours + word_offset, patch_len) != 0)
            return false; // no longer this hook's jump
        std::memcpy(bytes + word_offset, original + word_offset, patch_len);
        uint64_t desired = 0;
        std::memcpy(&desired, bytes, sizeof(desired));
        committed = swap_code_word(word_addr, current, desired).committed;
    }
    if (committed) {
        // block_ stays allocated on purpose: see the class comment.
        target_ = nullptr;
        block_ = nullptr;
        trampoline_ = nullptr;
        original_word_ = 0;
        patched_word_ = 0;
        installed_ = false;
    }
    return committed;
#else
    return false;
#endif
}

void* NearHook::trampoline() const noexcept
{
    return trampoline_;
}

bool NearHook::installed() const noexcept
{
    return installed_;
}

} // namespace vise::core
