#include <vise/jump_hook.hpp>

#include "hook_memory.hpp"

#include <algorithm>
#if VISE_NEAR_HOOK_WIN64
#include <cstdio>
#endif
#include <cstring>
#include <limits>

namespace vise::core {
namespace {

constexpr uint64_t kCanonicalUserMax = 0x00007FFFFFFFFFFFull;

bool fail(std::string* out_error, const char* message)
{
    if (out_error != nullptr)
        out_error->assign(message);
    return false;
}

bool valid_user_range(std::uintptr_t address, std::size_t length) noexcept
{
    return address != 0u && address <= kCanonicalUserMax && length != 0u &&
           length - 1u <= kCanonicalUserMax - address;
}

#if VISE_NEAR_HOOK_WIN64
bool seh_copy_bytes(void* dst, const void* src, std::size_t len) noexcept
{
#if defined(_MSC_VER)
    __try {
        std::memcpy(dst, src, len);
        return true;
    } __except (EXCEPTION_EXECUTE_HANDLER) {
        return false;
    }
#else
    std::memcpy(dst, src, len);
    return true;
#endif
}

bool query_mem_range(std::uintptr_t address, std::size_t length, bool require_exec) noexcept
{
    if (!valid_user_range(address, length))
        return false;
    const auto end = address + length;
    for (auto cursor = address; cursor < end;) {
        MEMORY_BASIC_INFORMATION info{};
        if (VirtualQuery(reinterpret_cast<const void*>(cursor), &info, sizeof(info)) == 0u ||
            info.State != MEM_COMMIT || (info.Protect & (PAGE_GUARD | PAGE_NOACCESS)) != 0u)
            return false;
        if (require_exec) {
            const DWORD prot = info.Protect & 0xFFu;
            if (prot != PAGE_EXECUTE && prot != PAGE_EXECUTE_READ &&
                prot != PAGE_EXECUTE_READWRITE && prot != PAGE_EXECUTE_WRITECOPY)
                return false;
        }
        const auto base = reinterpret_cast<std::uintptr_t>(info.BaseAddress);
        if (info.RegionSize > std::numeric_limits<std::uintptr_t>::max() - base ||
            base + info.RegionSize <= cursor)
            return false;
        cursor = std::min(end, base + info.RegionSize);
    }
    return true;
}

bool read_process_mem(std::uintptr_t address, std::span<uint8_t> out, void*) noexcept
{
    if (out.empty() || !query_mem_range(address, out.size(), false))
        return false;
    return seh_copy_bytes(out.data(), reinterpret_cast<const void*>(address), out.size());
}

bool is_process_exec(std::uintptr_t address, void*) noexcept
{
    return query_mem_range(address, 1u, true);
}

std::string format_prologue_mismatch_error(std::span<const uint8_t> observed)
{
    std::string msg = "jump hook target prologue does not match expected bytes (observed:";
    const std::size_t preview = std::min<std::size_t>(observed.size(), 16u);
    char hex[8]{};
    for (std::size_t i = 0u; i < preview; ++i) {
        std::snprintf(hex, sizeof(hex), " %02X", static_cast<unsigned>(observed[i]));
        msg.append(hex);
    }
    msg.push_back(')');
    return msg;
}
#endif

} // namespace

bool inspect_jump_hook_chain(std::uintptr_t entry,
                             std::uintptr_t detour,
                             std::span<const uint8_t> live,
                             std::span<const uint8_t> expected_prologue,
                             JumpHookMemReader read_mem,
                             JumpHookExecCheck is_exec,
                             void* user,
                             JumpHookChain& out) noexcept
{
    out = {};
    if (entry == 0u || live.size() != expected_prologue.size() ||
        expected_prologue.size() <= JumpHook::patch_len || expected_prologue.size() > 64u ||
        !valid_user_range(entry, expected_prologue.size()) || is_exec == nullptr) {
        return false;
    }

    std::size_t jump_len = 0u;
    std::uintptr_t dest = 0u;
    if (live[0] == 0xE9u) {
        int32_t disp = 0;
        std::memcpy(&disp, live.data() + 1u, sizeof(disp));
        const int64_t next_ip = static_cast<int64_t>(entry) + 5;
        const int64_t target_signed = next_ip + static_cast<int64_t>(disp);
        if (target_signed <= 0)
            return false;
        dest = static_cast<std::uintptr_t>(target_signed);
        jump_len = 5u;
    } else if (live.size() >= 6u && live[0] == 0xFFu && live[1] == 0x25u) {
        int32_t disp = 0;
        std::memcpy(&disp, live.data() + 2u, sizeof(disp));
        const int64_t next_ip = static_cast<int64_t>(entry) + 6;
        const int64_t slot_signed = next_ip + static_cast<int64_t>(disp);
        if (slot_signed <= 0)
            return false;
        const auto slot = static_cast<std::uintptr_t>(slot_signed);
        if (!valid_user_range(slot, sizeof(uint64_t)))
            return false;
        const bool overlaps_prologue =
            slot < entry + live.size() && slot + sizeof(uint64_t) > entry;
        uint64_t dest64 = 0u;
        if (slot == entry + 6u) {
            if (live.size() < 14u)
                return false;
            std::memcpy(&dest64, live.data() + 6u, sizeof(dest64));
            jump_len = 14u;
        } else {
            if (overlaps_prologue || read_mem == nullptr)
                return false;
            std::array<uint8_t, sizeof(uint64_t)> slot_bytes{};
            if (!read_mem(slot, slot_bytes, user))
                return false;
            std::memcpy(&dest64, slot_bytes.data(), sizeof(dest64));
            jump_len = 6u;
        }
        if (dest64 == 0u || dest64 > kCanonicalUserMax)
            return false;
        dest = static_cast<std::uintptr_t>(dest64);
    } else if (live.size() >= 12u && live[0] == 0x48u && live[1] == 0xB8u &&
               live[10] == 0xFFu && live[11] == 0xE0u) {
        uint64_t dest64 = 0u;
        std::memcpy(&dest64, live.data() + 2u, sizeof(dest64));
        if (dest64 == 0u || dest64 > kCanonicalUserMax)
            return false;
        dest = static_cast<std::uintptr_t>(dest64);
        jump_len = 12u;
    } else {
        return false;
    }

    if (!valid_user_range(dest, 1u) || dest == detour ||
        (dest >= entry && dest < entry + expected_prologue.size()) || !is_exec(dest, user)) {
        return false;
    }

    // Require untouched trailing stock bytes after the jump and any contiguous
    // NOP (0x90) or INT3 (0xCC) alignment padding placed by the prior hook.
    const std::size_t min_tail = jump_len <= 12u ? 4u : 2u;
    if (expected_prologue.size() < jump_len + min_tail)
        return false;
    const std::size_t max_used =
        std::min<std::size_t>(expected_prologue.size() - min_tail, std::max<std::size_t>(jump_len, 14u));

    std::size_t used = jump_len;
    while (used <= max_used) {
        if (std::memcmp(live.data() + used, expected_prologue.data() + used,
                        expected_prologue.size() - used) == 0) {
            out.target = dest;
            out.consumed_len = used;
            return true;
        }
        if (used == max_used || (live[used] != 0x90u && live[used] != 0xCCu))
            return false;
        ++used;
    }
    return false;
}

JumpHook::~JumpHook() noexcept
{
    (void)uninstall();
}

bool JumpHook::install(void* target, void* detour, std::span<const uint8_t> expected_prologue,
                       std::size_t move_len, std::optional<RipRelative> rip_relative,
                       std::string* out_error, std::atomic<void*>* out_trampoline)
{
    if (out_error != nullptr)
        out_error->clear();
    if (installed())
        return fail(out_error, "jump hook is already installed");
    if (target == nullptr || detour == nullptr || target == detour)
        return fail(out_error, "jump hook needs distinct, non-null target and detour addresses");
    if (move_len != 0u && (move_len < patch_len || move_len > 16u))
        return fail(out_error, "jump hook move_len must be zero or between 5 and 16 bytes");
    if (expected_prologue.size() < std::max(patch_len, move_len) || expected_prologue.size() > 64u)
        return fail(out_error, "jump hook expected_prologue must cover the patch and moved bytes");

    const auto address = reinterpret_cast<std::uintptr_t>(target);
    if (address % sizeof(uint64_t) + patch_len > sizeof(uint64_t))
        return fail(out_error, "jump hook target's first 5 bytes must lie within one aligned 8-byte word");

    if (rip_relative) {
        const auto [offset, length] = *rip_relative;
        if (length < 6u || length > 15u || offset > move_len || length > move_len - offset)
            return fail(out_error, "jump hook RIP-relative instruction must fit in the moved bytes");
        const auto modrm = expected_prologue[offset + length - 5u];
        if ((modrm & 0xC7u) != 0x05u)
            return fail(out_error, "jump hook RIP-relative instruction must end in ModRM and disp32");
        // The relocated operand still refers to the target, whose first five
        // bytes become the jump.
        int32_t disp32 = 0;
        std::memcpy(&disp32, expected_prologue.data() + offset + length - sizeof(disp32),
                    sizeof(disp32));
        if (offset + length + static_cast<std::size_t>(disp32) < patch_len)
            return fail(out_error, "jump hook RIP-relative operand must not refer to the patched bytes");
    }

#if VISE_NEAR_HOOK_WIN64
    auto* target_bytes = static_cast<uint8_t*>(target);
    std::array<uint8_t, 64> snapshot{};
    if (!read_process_mem(address, std::span(snapshot).first(expected_prologue.size()), nullptr))
        return fail(out_error, "jump hook target prologue is not readable");

    const auto live_span = std::span<const uint8_t>(snapshot.data(), expected_prologue.size());
    const bool exact_match =
        std::memcmp(live_span.data(), expected_prologue.data(), expected_prologue.size()) == 0;
    bool chained = false;
    JumpHookChain chain{};
    if (!exact_match) {
        if (move_len != 0u && out_trampoline != nullptr &&
            inspect_jump_hook_chain(address, reinterpret_cast<std::uintptr_t>(detour), live_span,
                                    expected_prologue, &read_process_mem, &is_process_exec,
                                    nullptr, chain)) {
            chained = true;
        } else {
            if (out_error != nullptr)
                *out_error = format_prologue_mismatch_error(live_span);
            return false;
        }
    }

    hook_memory::ExecutableBlock block(address);
    auto* stub = block.data();
    if (stub == nullptr)
        return fail(out_error, "no free memory within 2 GB of the jump hook target");

    int32_t displacement = 0;
    if (!hook_memory::rel32(address + patch_len, reinterpret_cast<std::uintptr_t>(stub), displacement))
        return fail(out_error, "jump hook stub is out of rel32 range");
    hook_memory::write_abs_jmp64(stub, reinterpret_cast<std::uintptr_t>(detour));

    uint8_t* trampoline = nullptr;
    if (move_len != 0u) {
        constexpr std::size_t trampoline_offset = 32u;
        trampoline = stub + trampoline_offset;
        if (chained) {
            // Forward through the verified prior entry detour rather than
            // copying or relocating its relative jump instruction.
            hook_memory::write_abs_jmp64(trampoline, chain.target);
        } else {
            std::memcpy(trampoline, snapshot.data(), move_len);
            if (rip_relative) {
                const std::size_t end = rip_relative->offset + rip_relative->length;
                auto* operand = trampoline + end - sizeof(int32_t);
                const auto reference = hook_memory::rel32_target(address + end, operand);
                int32_t relocated = 0;
                if (!hook_memory::rel32(reinterpret_cast<std::uintptr_t>(trampoline + end),
                                        reference, relocated))
                    return fail(out_error, "jump hook RIP-relative operand is out of trampoline range");
                std::memcpy(operand, &relocated, sizeof(relocated));
            }
            hook_memory::write_abs_jmp64(trampoline + move_len, address + move_len);
        }
    }
    if (!block.make_executable())
        return fail(out_error, "could not make the jump hook stub executable");

    std::array<uint8_t, patch_len> patch{0xE9u};
    std::memcpy(patch.data() + 1u, &displacement, sizeof(displacement));
    const auto result = hook_memory::patch_code(
        target_bytes, std::span(snapshot).first(expected_prologue.size()), 0u,
        patch, out_trampoline, trampoline);
    if (!result.committed)
        return fail(out_error, result.error);

    block.retain();
    target_ = target_bytes;
    trampoline_ = trampoline;
    std::copy_n(snapshot.begin(), patch_len, bytes_.original.begin());
    bytes_.patched = patch;
    if (!result.ok() && out_error != nullptr)
        out_error->assign(result.error);
    return true;
#else
    (void)out_trampoline;
    return fail(out_error, "jump hook is only supported on Windows x64");
#endif
}

bool JumpHook::uninstall() noexcept
{
#if VISE_NEAR_HOOK_WIN64
    if (!installed())
        return false;
    const auto result = hook_memory::patch_code(target_, bytes_.patched, 0u, bytes_.original);
    if (result.committed) {
        target_ = nullptr;
        trampoline_ = nullptr;
    }
    return result.committed;
#else
    return false;
#endif
}

} // namespace vise::core
