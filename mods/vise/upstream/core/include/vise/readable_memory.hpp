#pragma once

#include <cstddef>
#include <cstdint>

#if defined(_WIN32)
#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#ifndef NOMINMAX
#define NOMINMAX
#endif
#include <windows.h>

namespace vise::core {

// Probes one byte per page. VirtualQuery would scan every page up to the end of the
// region, which takes milliseconds per call when the game's heap is one committed
// block of 1 GB or more.
inline bool memory_readable(uintptr_t at, std::size_t size) noexcept
{
    const auto last = at + (size ? size - 1u : 0u);
    if (at < 0x10000u || last < at)
        return false;
    const auto process = GetCurrentProcess();
    for (auto page = at;;) {
        uint8_t byte;
        if (!ReadProcessMemory(process, reinterpret_cast<const void*>(page), &byte, 1u, nullptr))
            return false;
        const auto next = (page | 0xFFFu) + 1u;
        if (next == 0u || next > last)
            return true;
        page = next;
    }
}

} // namespace vise::core
#elif defined(PENGVIN_NATIVE)
extern "C" bool pengvin_vise_memory_readable(std::uintptr_t at, std::size_t size) noexcept;

namespace vise::core {

inline bool memory_readable(uintptr_t at, std::size_t size) noexcept
{
    return pengvin_vise_memory_readable(at, size);
}

} // namespace vise::core
#endif
