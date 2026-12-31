#pragma once

#include <array>
#include <cstddef>
#include <cstdint>
#include <utility>

namespace vise::core {

inline constexpr uintptr_t script_max_user_address = 0x00007FFFFFFEFFFFull;

struct ScriptMemoryRegion {
    uintptr_t base = 0u;
    uintptr_t end = 0u;
    bool readable = false;
    bool executable = false;
    // 0 when the caller does not care which allocation the pages belong to.
    uintptr_t allocation = 0u;
};

// Positive VirtualQuery results are hints. Callers must still guard the
// accesses and clear the cache on a fault, since mappings can change.
// Unreadable results are not stored: a later commit has to be visible.
template <std::size_t Capacity = 32u>
struct ScriptMemoryCache {
    static_assert(Capacity > 0u);

    struct SpanHint {
        uintptr_t address = 0u;
        std::size_t max = 0u;
        std::size_t length = 0u;
        uintptr_t allocation = 0u;
        bool covers_max = false;
        bool valid = false;
    };

    std::array<ScriptMemoryRegion, Capacity> regions{};
    std::array<uint64_t, Capacity> last_used{};
    uint64_t access_clock = 0u;
    std::size_t cursor = 0u;
    std::array<SpanHint, 4u> spans{};
    std::size_t span_cursor = 0u;

    void clear() noexcept
    {
        regions.fill({});
        last_used.fill(0u);
        access_clock = 0u;
        cursor = 0u;
        spans.fill({});
        span_cursor = 0u;
    }

    void touch(std::size_t index) noexcept
    {
        const uint64_t stamp = ++access_clock;
        last_used[index] = stamp;
        if (index > 0u) {
            const std::size_t promoted = index >> 1u;
            std::swap(regions[index], regions[promoted]);
            std::swap(last_used[index], last_used[promoted]);
        }
    }

    void store_region(const ScriptMemoryRegion& region) noexcept
    {
        if (region.base != 0u) {
            for (std::size_t i = 0u; i < Capacity; ++i) {
                if (regions[i].base == region.base && regions[i].end == region.end) {
                    regions[i] = region;
                    touch(i);
                    return;
                }
            }
        }
        std::size_t victim = 0u;
        uint64_t oldest = last_used[0];
        if (regions[0].base != 0u) {
            for (std::size_t i = 1u; i < Capacity; ++i) {
                if (regions[i].base == 0u) {
                    victim = i;
                    break;
                }
                if (last_used[i] < oldest) {
                    oldest = last_used[i];
                    victim = i;
                }
            }
        }
        regions[victim] = region;
        last_used[victim] = ++access_clock;
        cursor = (victim + 1u) % Capacity;
    }

    template <typename Query>
    bool contains(uintptr_t address, std::size_t size, bool executable, Query&& query) noexcept
    {
        if (address < 0x10000u || address > script_max_user_address || size == 0u ||
            size > script_max_user_address + 1u - address)
            return false;
        const uintptr_t end = address + size;
        const auto permits = [=](const ScriptMemoryRegion& region) {
            return address >= region.base && end <= region.end &&
                   (executable ? region.executable : region.readable);
        };
        for (std::size_t i = 0u; i < regions.size(); ++i) {
            if (permits(regions[i])) {
                touch(i);
                return true;
            }
        }
        ScriptMemoryRegion region{};
        if (!query(address, region) || !permits(region))
            return false;
        store_region(region);
        return true;
    }

    // Readable bytes from `address`, at most `max`, stopping at the first gap
    // or a different allocation. A run that already covers `max` is reused
    // with no further query. A shorter run is reused until `refresh_frontier`
    // is set, so a known hole is not queried on every call.
    template <typename Query>
    std::size_t readable_span(uintptr_t address, std::size_t max, bool refresh_frontier,
                              Query&& query) noexcept
    {
        if (address < 0x10000u || address > script_max_user_address || max == 0u ||
            max > script_max_user_address + 1u - address)
            return 0u;

        const auto extend = [&](uintptr_t start, std::size_t already, uintptr_t& allocation) noexcept {
            uintptr_t at = start + already;
            const uintptr_t end = start + max;
            bool have_allocation = allocation != 0u;
            while (at < end) {
                ScriptMemoryRegion region{};
                bool found = false;
                for (std::size_t i = 0u; i < regions.size(); ++i) {
                    const auto& cached = regions[i];
                    if (cached.readable && at >= cached.base && at < cached.end) {
                        region = cached;
                        touch(i);
                        found = true;
                        break;
                    }
                }
                if (!found) {
                    ScriptMemoryRegion probed{};
                    if (!query(at, probed) || !probed.readable || at < probed.base || at >= probed.end)
                        break;
                    store_region(probed);
                    region = probed;
                }
                if (region.allocation != 0u) {
                    if (!have_allocation) {
                        allocation = region.allocation;
                        have_allocation = true;
                    } else if (region.allocation != allocation) {
                        break;
                    }
                }
                if (region.end <= at)
                    break;
                at = region.end < end ? region.end : end;
            }
            return static_cast<std::size_t>(at - start);
        };

        for (auto& hint : spans) {
            if (!hint.valid || hint.address != address || hint.max != max)
                continue;
            if (hint.covers_max || !refresh_frontier)
                return hint.length;
            hint.length = extend(address, hint.length, hint.allocation);
            hint.covers_max = hint.length == max;
            return hint.length;
        }

        uintptr_t allocation = 0u;
        SpanHint hint;
        hint.address = address;
        hint.max = max;
        hint.length = extend(address, 0u, allocation);
        hint.allocation = allocation;
        hint.covers_max = hint.length == max;
        hint.valid = true;
        spans[span_cursor] = hint;
        span_cursor = (span_cursor + 1u) % spans.size();
        return hint.length;
    }
};

} // namespace vise::core
