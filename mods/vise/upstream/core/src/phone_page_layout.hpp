#pragma once

#include <algorithm>
#include <cstdint>

namespace vise::core {

struct PhonePageLayout {
    uint32_t index;
    uint32_t page_count;
    uint32_t capacity;
    uint32_t first_custom;
    uint32_t offset;
    uint32_t stock;
    uint32_t custom;

    constexpr uint32_t total() const noexcept { return stock + custom; }
};

// The first page includes all stock tiles, even disabled ones. Only overflow
// pages borrow stock wrappers and therefore lose the faded slots.
constexpr PhonePageLayout phone_page_layout(uint32_t stock, uint32_t room, uint32_t apps,
                                             uint32_t faded, uint32_t requested) noexcept
{
    const uint32_t first = std::min(apps, room > stock ? room - stock : 0u);
    const uint32_t capacity = room > faded ? room - faded : 1u;
    const uint32_t remaining = apps - first;
    const uint32_t pages = 1u + remaining / capacity + (remaining % capacity != 0u ? 1u : 0u);
    const uint32_t index = std::min(requested, pages - 1u);
    const uint32_t offset = index ? first + (index - 1u) * capacity : 0u;
    return {index, pages, capacity, first, offset, index ? 0u : stock,
            index ? std::min(capacity, apps - offset) : first};
}

} // namespace vise::core
