#pragma once

#include <vise_story_script.h>

#include <algorithm>
#include <cstring>
#include <cstddef>
#include <cstdint>

#ifdef _WIN32
#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#ifndef NOMINMAX
#define NOMINMAX
#endif
#include <windows.h>
#elif defined(PENGVIN_NATIVE)
#include <vise/fault_guard.hpp>
extern "C" bool pengvin_vise_memory_readable(std::uintptr_t at, std::size_t size) noexcept;
#endif

namespace vise::core {

struct ScriptProgramInfo {
    bool loaded = false;
    bool first_entry_valid = false;
    uint32_t script_hash = 0;
    uint32_t entry_count = 0;
    uint32_t first_entry_hash = 0;
    uint32_t first_entry_pc = 0;
    uint32_t first_entry_arg_count = 0;
};

#if defined(_WIN32) && defined(_MSC_VER)
// Sorted table of loaded programs in the 1.0.2.1 image.
inline constexpr uintptr_t kLoadedScrProgramsArrayRva = 0x0AB76980u;
inline constexpr uintptr_t kLoadedScrProgramsCountRva = 0x0AB76988u;

[[nodiscard]] inline bool script_program_readable(uintptr_t addr, size_t len) noexcept {
    if (addr < 0x10000u || len == 0u) {
        return false;
    }
    MEMORY_BASIC_INFORMATION mbi{};
    if (VirtualQuery(reinterpret_cast<const void*>(addr), &mbi, sizeof(mbi)) == 0) {
        return false;
    }
    if (mbi.State != MEM_COMMIT) {
        return false;
    }
    const DWORD prot = mbi.Protect & 0xFFu;
    const bool readable =
        prot == PAGE_READONLY || prot == PAGE_READWRITE ||
        prot == PAGE_WRITECOPY || prot == PAGE_EXECUTE_READ ||
        prot == PAGE_EXECUTE_READWRITE || prot == PAGE_EXECUTE_WRITECOPY;
    if (!readable || (mbi.Protect & (PAGE_GUARD | PAGE_NOACCESS)) != 0u) {
        return false;
    }
    const uintptr_t region_end = reinterpret_cast<uintptr_t>(mbi.BaseAddress) + mbi.RegionSize;
    return addr < region_end && len <= region_end - addr;
}

struct LoadedProgramSlot {
    uint32_t hash;
    uint32_t pad;
    uintptr_t program_ptr;
};
static_assert(sizeof(LoadedProgramSlot) == 16u);

#if defined(__clang__)
// MSVC-compatible Windows builds need SEH for concurrent program unloads.
#pragma clang diagnostic push
#pragma clang diagnostic ignored "-Wlanguage-extension-token"
#endif
inline uintptr_t loaded_program_1021(uintptr_t base, uint32_t script_hash) noexcept {
    if (base == 0u || script_hash == 0u) {
        return 0;
    }
    __try {
        const uintptr_t table_ptr_addr = base + kLoadedScrProgramsArrayRva;
        const uintptr_t count_addr = base + kLoadedScrProgramsCountRva;
        if (!script_program_readable(table_ptr_addr, sizeof(uintptr_t)) ||
            !script_program_readable(count_addr, sizeof(uint16_t))) {
            return 0;
        }
        const uintptr_t table_ptr = *reinterpret_cast<const uintptr_t*>(table_ptr_addr);
        const uint16_t count = *reinterpret_cast<const uint16_t*>(count_addr);
        if (table_ptr == 0u || count == 0u || count > 4096u) {
            return 0;
        }
        if (!script_program_readable(table_ptr, static_cast<size_t>(count) * sizeof(LoadedProgramSlot))) {
            return 0;
        }
        const auto* slots = reinterpret_cast<const LoadedProgramSlot*>(table_ptr);
        uint32_t lo = 0u;
        uint32_t hi = count;
        uintptr_t prog = 0u;
        while (lo < hi) {
            const uint32_t mid = lo + ((hi - lo) >> 1u);
            const uint32_t h = slots[mid].hash;
            if (h == script_hash) {
                prog = slots[mid].program_ptr;
                break;
            }
            if (h < script_hash) {
                lo = mid + 1u;
            } else {
                hi = mid;
            }
        }
        if (prog == 0u || !script_program_readable(prog, 0x108u)) {
            return 0;
        }
        const uint32_t hdr_hash = *reinterpret_cast<const uint32_t*>(prog + 0x10u);
        if (hdr_hash != script_hash) {
            return 0;
        }
        return prog;
    } __except (EXCEPTION_EXECUTE_HANDLER) {
        return 0;
    }
}
#elif defined(PENGVIN_NATIVE)
inline constexpr uintptr_t kLoadedScrProgramsArrayRva = 0x0AB76980u;
inline constexpr uintptr_t kLoadedScrProgramsCountRva = 0x0AB76988u;

[[nodiscard]] inline bool script_program_readable(uintptr_t addr, size_t len) noexcept {
    return pengvin_vise_memory_readable(addr, len);
}

struct LoadedProgramSlot {
    uint32_t hash;
    uint32_t pad;
    uintptr_t program_ptr;
};
static_assert(sizeof(LoadedProgramSlot) == 16u);

inline uintptr_t loaded_program_1021(uintptr_t base, uint32_t script_hash) noexcept {
    if (base == 0u || script_hash == 0u) {
        return 0u;
    }
    struct LookupCtx {
        uintptr_t base;
        uint32_t script_hash;
        uintptr_t result;
    } ctx{base, script_hash, 0u};
    const auto rep = invoke_guarded([](void* u) {
        auto& c = *static_cast<LookupCtx*>(u);
        const uintptr_t table_ptr_addr = c.base + kLoadedScrProgramsArrayRva;
        const uintptr_t count_addr = c.base + kLoadedScrProgramsCountRva;
        if (!script_program_readable(table_ptr_addr, sizeof(uintptr_t)) ||
            !script_program_readable(count_addr, sizeof(uint16_t))) {
            return;
        }
        const uintptr_t table_ptr = *reinterpret_cast<const uintptr_t*>(table_ptr_addr);
        const uint16_t count = *reinterpret_cast<const uint16_t*>(count_addr);
        if (table_ptr == 0u || count == 0u || count > 4096u) {
            return;
        }
        if (!script_program_readable(table_ptr, static_cast<size_t>(count) * sizeof(LoadedProgramSlot))) {
            return;
        }
        const auto* slots = reinterpret_cast<const LoadedProgramSlot*>(table_ptr);
        uint32_t lo = 0u;
        uint32_t hi = count;
        uintptr_t prog = 0u;
        while (lo < hi) {
            const uint32_t mid = lo + ((hi - lo) >> 1u);
            const uint32_t h = slots[mid].hash;
            if (h == c.script_hash) {
                prog = slots[mid].program_ptr;
                break;
            }
            if (h < c.script_hash) {
                lo = mid + 1u;
            } else {
                hi = mid;
            }
        }
        if (prog == 0u || !script_program_readable(prog, 0x108u)) {
            return;
        }
        if (*reinterpret_cast<const uint32_t*>(prog + 0x10u) == c.script_hash) {
            c.result = prog;
        }
    }, &ctx);
    return rep.faulted ? 0u : ctx.result;
}
#else
inline uintptr_t loaded_program_1021(uintptr_t, uint32_t) noexcept { return 0; }
inline bool script_program_readable(uintptr_t, size_t) noexcept { return false; }
#endif

using ProgramEntryRecord = vise_story_entry_v1;
static_assert(sizeof(ProgramEntryRecord) == 12u);

// The reader must validate the complete span before any field is copied.
// Live callers additionally guard against the program unloading during a read.
struct ScriptProgramView {
    uintptr_t program;
    bool (*readable)(uintptr_t, size_t) = script_program_readable;

    template<class T>
    static T field(uintptr_t address) noexcept {
        const volatile uintptr_t raw = address;
        if (raw == 0u) {
            return T{};
        }
        T value{};
        std::memcpy(&value, reinterpret_cast<const void*>(static_cast<uintptr_t>(raw)), sizeof(value));
        return value;
    }

    bool valid(uintptr_t address, size_t size) const noexcept {
        return address && size && address <= UINTPTR_MAX - size && readable(address, size);
    }

    bool entries(uint32_t hash, ScriptProgramInfo& info, ProgramEntryRecord* out = nullptr,
                 uint32_t capacity = 0) const noexcept {
        info = {};
        if (!hash || !valid(program, 0x108u) || field<uint32_t>(program + 0x10u) != hash)
            return false;
        const auto count = field<uint32_t>(program + 0xC8u);
        const auto table = field<uintptr_t>(program + 0x100u);
        if (count > VISE_STORY_MAX_ENTRIES ||
            (count && !valid(table, count * sizeof(ProgramEntryRecord))))
            return false;
        info.loaded = true;
        info.script_hash = hash;
        info.entry_count = count;
        if (count) {
            const auto first = field<ProgramEntryRecord>(table);
            info.first_entry_valid = true;
            info.first_entry_hash = first.hash;
            info.first_entry_pc = first.pc;
            info.first_entry_arg_count = first.arg_count;
            if (out && capacity)
                std::memcpy(out, reinterpret_cast<const void*>(table),
                            (std::min)(count, capacity) * sizeof(ProgramEntryRecord));
        }
        return true;
    }
};

inline bool inspect_loaded_program_1021(uintptr_t base, uint32_t hash, ScriptProgramInfo& info,
                                        ProgramEntryRecord* entries = nullptr,
                                        uint32_t capacity = 0) noexcept {
#if defined(_WIN32) && defined(_MSC_VER)
    __try {
        return ScriptProgramView{loaded_program_1021(base, hash)}.entries(hash, info, entries, capacity);
    } __except (EXCEPTION_EXECUTE_HANDLER) {
        info = {};
        return false;
    }
#elif defined(PENGVIN_NATIVE)
    struct InspectCtx {
        uintptr_t base;
        uint32_t hash;
        ScriptProgramInfo* info;
        ProgramEntryRecord* entries;
        uint32_t capacity;
        bool ok;
    } ctx{base, hash, &info, entries, capacity, false};
    const auto rep = invoke_guarded([](void* u) {
        auto& c = *static_cast<InspectCtx*>(u);
        c.ok = ScriptProgramView{loaded_program_1021(c.base, c.hash)}.entries(
            c.hash, *c.info, c.entries, c.capacity);
    }, &ctx);
    if (rep.faulted) {
        info = {};
        return false;
    }
    return ctx.ok;
#else
    return ScriptProgramView{loaded_program_1021(base, hash)}.entries(hash, info, entries, capacity);
#endif
}

#if defined(_WIN32) && defined(_MSC_VER) && defined(__clang__)
#pragma clang diagnostic pop
#endif

} // namespace vise::core
