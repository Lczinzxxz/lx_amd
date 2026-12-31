#include "hook_memory.hpp"

#if VISE_NEAR_HOOK_WIN64

#include <algorithm>
#include <cstring>
#include <limits>

namespace vise::core::hook_memory {
namespace {

// A little under 2 GB either way, so every byte of the block is in rel32 range.
constexpr std::uintptr_t near_range = 0x7FF00000u;

std::uintptr_t align_down(std::uintptr_t v, std::uintptr_t a) noexcept
{
    return v - (v % a);
}

bool align_up_checked(std::uintptr_t v, std::uintptr_t a, std::uintptr_t& out) noexcept
{
    const std::uintptr_t rem = v % a;
    if (rem == 0u) {
        out = v;
        return true;
    }
    const std::uintptr_t add = a - rem;
    if (v > std::numeric_limits<std::uintptr_t>::max() - add)
        return false;
    out = v + add;
    return true;
}

void* try_alloc_at(std::uintptr_t addr, std::size_t size) noexcept
{
    MEMORY_BASIC_INFORMATION mbi{};
    if (VirtualQuery(reinterpret_cast<void*>(addr), &mbi, sizeof(mbi)) == 0)
        return nullptr;
    if (mbi.State != MEM_FREE || mbi.RegionSize < size)
        return nullptr;
    return VirtualAlloc(reinterpret_cast<void*>(addr), size, MEM_RESERVE | MEM_COMMIT,
                        PAGE_READWRITE);
}

SwapResult swap_code_bytes(uint8_t* site, std::span<const uint8_t> expected,
                           std::span<const uint8_t> replacement) noexcept
{
    const auto address = reinterpret_cast<std::uintptr_t>(site);
    const auto word_addr = align_down(address, sizeof(uint64_t));
    const auto word_offset = address - word_addr;
    if (word_offset + replacement.size() <= sizeof(uint64_t)) {
        const uint64_t current = read_code_word(word_addr);
        uint64_t desired = current;
        auto* bytes = reinterpret_cast<uint8_t*>(&desired) + word_offset;
        if (std::memcmp(bytes, expected.data(), expected.size()) != 0)
            return {SwapStatus::changed, false};
        std::memcpy(bytes, replacement.data(), replacement.size());
        return swap_code_word(word_addr, current, desired);
    }
    if (replacement.size() != sizeof(int32_t))
        return {SwapStatus::changed, false};

    const auto next_word_addr = word_addr + sizeof(uint64_t);
    const std::size_t first_len = sizeof(uint64_t) - word_offset;
    const std::size_t second_len = replacement.size() - first_len;

    const uint64_t cur0 = read_code_word(word_addr);
    const uint64_t cur1 = read_code_word(next_word_addr);
    uint64_t des0 = cur0;
    uint64_t des1 = cur1;
    auto* bytes0 = reinterpret_cast<uint8_t*>(&des0) + word_offset;
    auto* bytes1 = reinterpret_cast<uint8_t*>(&des1);
    if (std::memcmp(bytes0, expected.data(), first_len) != 0 ||
        std::memcmp(bytes1, expected.data() + first_len, second_len) != 0)
        return {SwapStatus::changed, false};
    std::memcpy(bytes0, replacement.data(), first_len);
    std::memcpy(bytes1, replacement.data() + first_len, second_len);

    // Other threads are already suspended outside the patched instruction by patch_code.
    auto* const addr0 = reinterpret_cast<void*>(word_addr);
    auto* const addr1 = reinterpret_cast<void*>(next_word_addr);
    const bool same_page = word_addr / block_size == next_word_addr / block_size;
    DWORD old0 = 0;
    DWORD old1 = 0;
    if (same_page) {
        if (!VirtualProtect(addr0, 2u * sizeof(uint64_t), PAGE_EXECUTE_READWRITE, &old0))
            return {SwapStatus::protect_failed, false};
    } else {
        if (!VirtualProtect(addr0, sizeof(uint64_t), PAGE_EXECUTE_READWRITE, &old0))
            return {SwapStatus::protect_failed, false};
        if (!VirtualProtect(addr1, sizeof(uint64_t), PAGE_EXECUTE_READWRITE, &old1)) {
            DWORD dummy = 0;
            if (!VirtualProtect(addr0, sizeof(uint64_t), old0, &dummy))
                return {SwapStatus::restore_protect_failed, false};
            return {SwapStatus::protect_failed, false};
        }
    }

    auto restore_prot = [&]() noexcept -> bool {
        DWORD dummy = 0;
        if (same_page)
            return VirtualProtect(addr0, 2u * sizeof(uint64_t), old0, &dummy) != 0;
        const bool ok1 = VirtualProtect(addr1, sizeof(uint64_t), old1, &dummy) != 0;
        const bool ok0 = VirtualProtect(addr0, sizeof(uint64_t), old0, &dummy) != 0;
        return ok0 && ok1;
    };

    const auto prior0 = static_cast<uint64_t>(InterlockedCompareExchange64(
        reinterpret_cast<volatile LONG64*>(word_addr), static_cast<LONG64>(des0),
        static_cast<LONG64>(cur0)));
    if (prior0 != cur0) {
        const bool restored = restore_prot();
        return {restored ? SwapStatus::changed : SwapStatus::restore_protect_failed, false};
    }

    const auto prior1 = static_cast<uint64_t>(InterlockedCompareExchange64(
        reinterpret_cast<volatile LONG64*>(next_word_addr), static_cast<LONG64>(des1),
        static_cast<LONG64>(cur1)));
    if (prior1 != cur1) {
        (void)InterlockedCompareExchange64(
            reinterpret_cast<volatile LONG64*>(word_addr), static_cast<LONG64>(cur0),
            static_cast<LONG64>(des0));
        const bool restored = restore_prot();
        return {restored ? SwapStatus::changed : SwapStatus::restore_protect_failed, false};
    }

    const bool restored = restore_prot();
    const bool flushed =
        FlushInstructionCache(GetCurrentProcess(), addr0, 2u * sizeof(uint64_t)) != 0;
    if (!restored)
        return {SwapStatus::restore_protect_failed, true};
    if (!flushed)
        return {SwapStatus::flush_failed, true};
    return {SwapStatus::ok, true};
}

} // namespace

void write_abs_jmp64(uint8_t* dst, std::uintptr_t address) noexcept
{
    // FF 25 00 00 00 00 <u64> : jmp qword ptr [rip + 0]
    dst[0] = 0xFFu;
    dst[1] = 0x25u;
    dst[2] = 0x00u;
    dst[3] = 0x00u;
    dst[4] = 0x00u;
    dst[5] = 0x00u;
    const uint64_t addr64 = static_cast<uint64_t>(address);
    std::memcpy(dst + 6u, &addr64, sizeof(addr64));
}

// Allocates `size` bytes within near_range of `target`: first below it,
// nearest first, then above it.
void* alloc_near(std::uintptr_t target, std::size_t size) noexcept
{
    SYSTEM_INFO si{};
    GetSystemInfo(&si);
    const std::uintptr_t gran = std::max<std::uintptr_t>(si.dwAllocationGranularity, 4096u);
    const auto app_min = reinterpret_cast<std::uintptr_t>(si.lpMinimumApplicationAddress);
    const auto app_max = reinterpret_cast<std::uintptr_t>(si.lpMaximumApplicationAddress);
    std::uintptr_t min_aligned = 0u;
    if (!align_up_checked(app_min, gran, min_aligned))
        return nullptr;
    const std::uintptr_t lo =
        std::max<std::uintptr_t>(target > near_range ? target - near_range : 0u, min_aligned);
    const std::uintptr_t max_near =
        target <= std::numeric_limits<std::uintptr_t>::max() - near_range
            ? target + near_range
            : std::numeric_limits<std::uintptr_t>::max();
    const std::uintptr_t hi = std::min<std::uintptr_t>(max_near, app_max);

    std::uintptr_t addr = align_down(target, gran);
    while (addr >= lo && addr - lo >= gran) {
        addr -= gran;
        MEMORY_BASIC_INFORMATION mbi{};
        if (VirtualQuery(reinterpret_cast<void*>(addr), &mbi, sizeof(mbi)) == 0)
            break;
        if (mbi.State == MEM_FREE) {
            if (void* p = try_alloc_at(addr, size))
                return p;
        } else {
            // Skip the rest of this allocation in one step.
            const auto alloc_base = reinterpret_cast<std::uintptr_t>(mbi.AllocationBase);
            std::uintptr_t next_addr = 0u;
            if (alloc_base != 0u && alloc_base < addr &&
                align_up_checked(alloc_base, gran, next_addr) && next_addr <= addr)
                addr = next_addr;
        }
    }

    if (!align_up_checked(target, gran, addr))
        return nullptr;
    while (hi >= size && addr <= hi - size) {
        MEMORY_BASIC_INFORMATION mbi{};
        if (VirtualQuery(reinterpret_cast<void*>(addr), &mbi, sizeof(mbi)) == 0)
            break;
        if (mbi.State == MEM_FREE) {
            if (void* p = try_alloc_at(addr, size))
                return p;
            if (addr > std::numeric_limits<std::uintptr_t>::max() - gran)
                break;
            addr += gran;
        } else {
            const auto base_addr = reinterpret_cast<std::uintptr_t>(mbi.BaseAddress);
            if (mbi.RegionSize > std::numeric_limits<std::uintptr_t>::max() - base_addr)
                break;
            const std::uintptr_t region_end = base_addr + mbi.RegionSize;
            std::uintptr_t next_region = 0u;
            if (!align_up_checked(region_end, gran, next_region))
                break;
            if (addr > std::numeric_limits<std::uintptr_t>::max() - gran)
                break;
            addr = std::max(next_region, addr + gran);
        }
    }
    return nullptr;
}

// Replaces the 8-byte aligned word at `word_addr` if it still holds `expected`.
SwapResult swap_code_word(std::uintptr_t word_addr, uint64_t expected, uint64_t desired) noexcept
{
    auto* const address = reinterpret_cast<void*>(word_addr);
    DWORD old_prot = 0;
    if (!VirtualProtect(address, sizeof(uint64_t), PAGE_EXECUTE_READWRITE, &old_prot))
        return {SwapStatus::protect_failed, false};
    const auto prior = static_cast<uint64_t>(InterlockedCompareExchange64(
        reinterpret_cast<volatile LONG64*>(word_addr), static_cast<LONG64>(desired),
        static_cast<LONG64>(expected)));
    DWORD restore_prot = 0;
    const bool restored =
        VirtualProtect(address, sizeof(uint64_t), old_prot, &restore_prot) != 0;
    if (prior != expected) {
        return {restored ? SwapStatus::changed : SwapStatus::restore_protect_failed, false};
    }
    const bool flushed =
        FlushInstructionCache(GetCurrentProcess(), address, sizeof(uint64_t)) != 0;
    if (!restored)
        return {SwapStatus::restore_protect_failed, true};
    if (!flushed)
        return {SwapStatus::flush_failed, true};
    return {SwapStatus::ok, true};
}

// The aligned 8-byte word at `word_addr`, read in one access.
uint64_t read_code_word(std::uintptr_t word_addr) noexcept
{
    return *reinterpret_cast<const volatile uint64_t*>(word_addr);
}

bool rel32(std::uintptr_t end, std::uintptr_t target, int32_t& out) noexcept
{
    // Windows x64 user addresses fit in a signed 64-bit integer.
    const auto delta = static_cast<int64_t>(target) - static_cast<int64_t>(end);
    if (delta < INT32_MIN || delta > INT32_MAX)
        return false;
    out = static_cast<int32_t>(delta);
    return true;
}

std::uintptr_t rel32_target(std::uintptr_t end, const uint8_t* operand) noexcept
{
    int32_t displacement = 0;
    std::memcpy(&displacement, operand, sizeof(displacement));
    return end + static_cast<std::uintptr_t>(displacement);
}

ExecutableBlock::~ExecutableBlock() noexcept
{
    if (data_ != nullptr)
        (void)VirtualFree(data_, 0, MEM_RELEASE);
}

bool ExecutableBlock::make_executable(std::size_t length) const noexcept
{
    DWORD old_prot = 0;
    return VirtualProtect(data_, length, PAGE_EXECUTE_READ, &old_prot) != 0 &&
           FlushInstructionCache(GetCurrentProcess(), data_, length) != 0;
}

PatchResult patch_code(uint8_t* site, std::span<const uint8_t> expected, std::size_t offset,
                       std::span<const uint8_t> replacement, std::atomic<void*>* published,
                       void* value) noexcept
{
    const auto start = reinterpret_cast<std::uintptr_t>(site);
    const auto end = start + offset + replacement.size();
    for (int attempt = 0; attempt < patch_attempts; ++attempt) {
        OtherThreadsSuspended others;
        if (!others.suspend())
            return {"the process's threads could not be suspended for the patch", false};
        if (others.any_inside(start, end)) {
            others.resume();
            Sleep(1);
            continue;
        }
        if (std::memcmp(site, expected.data(), expected.size()) != 0) {
            const auto first = std::mismatch(site, site + expected.size(), expected.begin()).first;
            return {"hook target bytes do not match", false, static_cast<std::size_t>(first - site)};
        }
        void* previous = nullptr;
        if (published != nullptr)
            previous = published->exchange(value, std::memory_order_acq_rel);
        const SwapResult swap =
            swap_code_bytes(site + offset, expected.subspan(offset, replacement.size()), replacement);
        if (!swap.committed && published != nullptr)
            published->store(previous, std::memory_order_release);
        switch (swap.status) {
        case SwapStatus::ok:
            return {nullptr, true};
        case SwapStatus::protect_failed:
            return {"hook target could not be made writable", false};
        case SwapStatus::changed:
            return {"hook target bytes changed before patching", false};
        case SwapStatus::restore_protect_failed:
            return {swap.committed
                        ? "hook is installed, but its page protection could not be restored"
                        : "hook target changed and page protection could not be restored",
                    swap.committed};
        case SwapStatus::flush_failed:
            return {"hook is installed, but the instruction cache could not be flushed", true};
        }
    }
    return {"a thread stayed inside the hook patch", false};
}

} // namespace vise::core::hook_memory

#endif
