#pragma once

#include <algorithm>
#include <cstdint>
#include <span>

namespace vise::compat {

// 1.0.2.1 CVehicleModComponent. Live reads must be inside the bridge's
// guarded script-thread call. Pending lists store their pointers inline.
inline int vehicle_parts_snapshot(uintptr_t mods, uint32_t* out, int cap) noexcept
{
    constexpr uint32_t limit = 4096;
    const auto count = *reinterpret_cast<const uint32_t*>(mods + 0x304u);
    const auto table = *reinterpret_cast<const uintptr_t* const*>(mods + 0x308u);
    if (count > limit || (!table && count))
        return -1;

    const auto pending = [mods](uintptr_t offset) -> std::span<const uintptr_t> {
        const auto list = *reinterpret_cast<const uintptr_t*>(mods + offset);
        if (!list)
            return {};
        const auto size = *reinterpret_cast<const uint32_t*>(list + 0x0cu);
        if (size > limit)
            return {};
        return {reinterpret_cast<const uintptr_t*>(list + 0x10u), size};
    };
    const auto hash = [](uintptr_t item) {
        return *reinterpret_cast<const uint32_t*>(item + 0x20u);
    };
    int total = 0;
    const auto append = [&](uint32_t part) {
        // Upstream checks duplicates only against the caller's written prefix.
        const int stored = std::min(cap, total);
        if (stored && std::find(out, out + stored, part) != out + stored)
            return;
        if (total < cap)
            out[total] = part;
        ++total;
    };
    const auto removed = pending(0x290u);
    for (uint32_t i = 0; i < count; ++i) {
        if (!table[i])
            continue;
        const uint32_t part = hash(table[i]);
        if (std::ranges::none_of(removed, [&](uintptr_t item) { return item && hash(item) == part; }))
            append(part);
    }
    for (const auto item : pending(0x288u)) {
        if (item)
            append(hash(item));
    }
    return total;
}

} // namespace vise::compat
