#include "scarlett_image.hpp"

#if !defined(_WIN32) || defined(PENGVIN_NATIVE)
#include <pengvin_host.hpp>
#include <chrono>

namespace vise::scarlett {
namespace {

uint64_t monotonic_ms() noexcept {
    using namespace std::chrono;
    return static_cast<uint64_t>(duration_cast<milliseconds>(steady_clock::now().time_since_epoch()).count());
}

Image find_image() noexcept {
    const auto* h = pengvin_vise_host();
    if (!h) {
        return {};
    }
    return checked_image(h->title_base, h->title_image_size, h->title_timestamp);
}

} // namespace

bool executable_code_at(uintptr_t address) noexcept {
    if (address == 0u) {
        return false;
    }
    const auto* h = pengvin_vise_host();
    if (!h) {
        return false;
    }
    if (const auto* rh = PENGVIN_VISE_HOST_WITH(regions); rh && rh->regions.query) {
        pengvin_memory_region_t reg{};
        reg.size = sizeof(reg);
        if (!rh->regions.query(rh->regions.ctx, address, &reg)) {
            return false;
        }
        constexpr uint32_t kMemCommit = 0x1000u;
        constexpr uint32_t kNoReadMask = 0x100u | 0x01u; // PAGE_GUARD | PAGE_NOACCESS
        constexpr uint32_t kExecMask = 0x10u | 0x20u | 0x40u | 0x80u;
        return reg.state == kMemCommit && (reg.protect & kNoReadMask) == 0u &&
               (reg.protect & kExecMask) != 0u;
    }
    return h->title_base != 0u && address >= h->title_base &&
           address < h->title_base + h->title_image_size;
}

Image resolve_image(ImageCache& cache) noexcept {
    return cache.resolve(monotonic_ms(), find_image, [](Image image) {
        const auto cur = find_image();
        return cur.base == image.base && cur.size == image.size;
    });
}

} // namespace vise::scarlett
#else
#include <Windows.h>
// K32EnumProcessModules lives in kernel32 on Win7+. psapi.h maps the
// EnumProcessModules declaration onto it when PSAPI_VERSION is 2.
#if defined(PSAPI_VERSION) && PSAPI_VERSION < 2
#  undef PSAPI_VERSION
#endif
#ifndef PSAPI_VERSION
#  define PSAPI_VERSION 2
#endif
#include <psapi.h>

#include <algorithm>
#include <cstring>
#include <limits>
#include <vector>

namespace vise::scarlett {
namespace {

constexpr uintptr_t kRvaGetDeviceThunk = 0x00968480u;

bool is_readable_region(uintptr_t addr, size_t bytes) noexcept {
    if (addr == 0u || bytes == 0u || addr > std::numeric_limits<uintptr_t>::max() - bytes) {
        return false;
    }
    MEMORY_BASIC_INFORMATION mbi{};
    if (!VirtualQuery(reinterpret_cast<const void*>(addr), &mbi, sizeof(mbi))) {
        return false;
    }
    if (mbi.State != MEM_COMMIT || (mbi.Protect & (PAGE_GUARD | PAGE_NOACCESS)) != 0u) {
        return false;
    }
    const uintptr_t region_end = reinterpret_cast<uintptr_t>(mbi.BaseAddress) + mbi.RegionSize;
    return (addr + bytes) <= region_end;
}

bool safe_read_bytes(uintptr_t addr, void* dst, size_t len) noexcept {
    if (!is_readable_region(addr, len)) {
        return false;
    }
#if defined(_MSC_VER)
    __try {
        std::memcpy(dst, reinterpret_cast<const void*>(addr), len);
        return true;
    } __except (EXCEPTION_EXECUTE_HANDLER) {
        return false;
    }
#else
    SIZE_T got = 0;
    return ReadProcessMemory(GetCurrentProcess(), reinterpret_cast<LPCVOID>(addr), dst, len, &got) != 0 &&
           got == len;
#endif
}

Image match_scarlett_image_at(uintptr_t base) noexcept {
    IMAGE_DOS_HEADER dos{};
    if (!safe_read_bytes(base, &dos, sizeof(dos)) || dos.e_magic != IMAGE_DOS_SIGNATURE) {
        return {};
    }
    if (dos.e_lfanew <= 0 || dos.e_lfanew > 0x4000) {
        return {};
    }
    IMAGE_NT_HEADERS64 nt{};
    if (!safe_read_bytes(base + static_cast<uintptr_t>(dos.e_lfanew), &nt, sizeof(nt))) {
        return {};
    }
    if (nt.Signature != IMAGE_NT_SIGNATURE || nt.FileHeader.Machine != IMAGE_FILE_MACHINE_AMD64 ||
        nt.OptionalHeader.Magic != IMAGE_NT_OPTIONAL_HDR64_MAGIC) {
        return {};
    }
    const auto image = checked_image(base, nt.OptionalHeader.SizeOfImage, nt.FileHeader.TimeDateStamp);
    // VODKA also maps a read-only PE copy. Check a known .text RVA.
    return image.base && executable_code_at(base + kRvaGetDeviceThunk) ? image : Image{};
}

Image first_matching_module(const HMODULE* mods, size_t count) noexcept {
    if (mods == nullptr) {
        return {};
    }
    for (size_t i = 0; i < count; ++i) {
        const uintptr_t base = reinterpret_cast<uintptr_t>(mods[i]);
        if (const auto image = match_scarlett_image_at(base); image.base) {
            return image;
        }
    }
    return {};
}

// Loaded modules, not a raw address walk. Returns an empty result when the list is empty or
// the call fails so the caller can fall through without treating that as a miss.
Image find_loaded_scarlett_module() noexcept {
    constexpr size_t kStackModules = 1024u;
    constexpr size_t kMaxModules = 65536u;
    HMODULE mods[kStackModules]{};
    static_assert(sizeof(mods) == kStackModules * sizeof(HMODULE));
    static_assert(sizeof(mods) <= static_cast<size_t>(std::numeric_limits<DWORD>::max()));

    DWORD need = 0;
    if (K32EnumProcessModules(GetCurrentProcess(), mods, static_cast<DWORD>(sizeof(mods)), &need) == FALSE ||
        need == 0u) {
        return {};
    }

    const size_t stacked = std::min(kStackModules, static_cast<size_t>(need / sizeof(HMODULE)));
    if (need <= static_cast<DWORD>(sizeof(mods))) {
        return first_matching_module(mods, stacked);
    }

    const auto early = first_matching_module(mods, stacked);
    if (early.base) {
        return early;
    }

    size_t slots = static_cast<size_t>(need / sizeof(HMODULE));
    if (slots > kMaxModules) {
        slots = kMaxModules;
    }
    if (slots == 0u) {
        return {};
    }

    try {
        std::vector<HMODULE> buf(slots);
        const size_t bytes = buf.size() * sizeof(HMODULE);
        if (bytes == 0u || bytes > static_cast<size_t>(std::numeric_limits<DWORD>::max())) {
            return {};
        }
        DWORD need2 = 0;
        if (K32EnumProcessModules(GetCurrentProcess(), buf.data(), static_cast<DWORD>(bytes), &need2) == FALSE ||
            need2 == 0u) {
            return {};
        }
        const size_t count = std::min(buf.size(), static_cast<size_t>(need2 / sizeof(HMODULE)));
        return first_matching_module(buf.data(), count);
    } catch (...) {
        return {};
    }
}

Image find_image() noexcept {
    // Fast path: check canonical Xbox/Scarlett load address first
    constexpr uintptr_t kDefaultBase = 0x140000000ULL;
    if (const auto image = match_scarlett_image_at(kDefaultBase); image.base) {
        return image;
    }

    // VODKA maps a read-only copy of this PE below the running larp-image DLL.
    // The loader list names the live module. A failed or empty enum falls
    // through to the walk and is not itself a cached miss.
    const auto loaded = find_loaded_scarlett_module();
    if (loaded.base) {
        return loaded;
    }

    // Non-LDR loaders never show up above. Prefer a MEM_IMAGE mapping, and
    // keep the first other executable mapping for a manual map.
    Image plain_match{};
    uintptr_t cursor = 0x10000u;
    constexpr uintptr_t kMaxUserAddr = 0x00007FFFFFFF0000ULL;
    while (cursor < kMaxUserAddr) {
        MEMORY_BASIC_INFORMATION mbi{};
        if (!VirtualQuery(reinterpret_cast<const void*>(cursor), &mbi, sizeof(mbi))) {
            break;
        }
        const uintptr_t region_base = reinterpret_cast<uintptr_t>(mbi.BaseAddress);
        const uintptr_t next = region_base + mbi.RegionSize;
        if (next <= cursor) {
            break;
        }
        if (mbi.State == MEM_COMMIT &&
            reinterpret_cast<uintptr_t>(mbi.AllocationBase) == region_base &&
            (mbi.Protect & (PAGE_GUARD | PAGE_NOACCESS)) == 0u) {
            const auto image = match_scarlett_image_at(region_base);
            if (image.base && mbi.Type == MEM_IMAGE) {
                return image;
            }
            if (!plain_match.base) {
                plain_match = image;
            }
        }
        cursor = next;
    }
    return plain_match;
}

} // namespace

bool executable_code_at(uintptr_t address) noexcept {
    MEMORY_BASIC_INFORMATION mbi{};
    if (!VirtualQuery(reinterpret_cast<const void*>(address), &mbi, sizeof(mbi))) {
        return false;
    }
    if (mbi.State != MEM_COMMIT || (mbi.Protect & (PAGE_GUARD | PAGE_NOACCESS)) != 0u) {
        return false;
    }
    switch (mbi.Protect & 0xFFu) {
    case PAGE_EXECUTE:
    case PAGE_EXECUTE_READ:
    case PAGE_EXECUTE_READWRITE:
    case PAGE_EXECUTE_WRITECOPY:
        return true;
    default:
        return false;
    }
}

Image resolve_image(ImageCache& cache) noexcept {
    return cache.resolve(GetTickCount64(), find_image, [](Image image) {
        return match_scarlett_image_at(image.base).size == image.size;
    });
}

} // namespace vise::scarlett
#endif
