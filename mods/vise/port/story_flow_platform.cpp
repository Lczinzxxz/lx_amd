#include "story_flow_platform.hpp"

#include "pengvin_host.hpp"
#include "title_code.hpp"

namespace vise::core {

bool story_title_code(std::uintptr_t at, std::uint8_t* out, std::size_t len) noexcept
{
    return pengvin_vise_title_code(reinterpret_cast<const void*>(at), out, len);
}

bool story_region(std::uintptr_t at, StoryRegion& out) noexcept
{
    const pengvin_host_api_t* host = PENGVIN_VISE_HOST_WITH(regions);
    if (!host || !host->regions.query)
        return false;
    pengvin_memory_region_t region{};
    region.size = sizeof(region);
    if (!host->regions.query(host->regions.ctx, at, &region))
        return false;
    out.BaseAddress = reinterpret_cast<void*>(region.base);
    out.AllocationBase = reinterpret_cast<void*>(region.allocation_base);
    out.RegionSize = static_cast<std::size_t>(region.region_size);
    out.State = region.state;
    out.Protect = region.protect;
    return true;
}

bool story_readable(std::uintptr_t at, std::size_t size) noexcept
{
    // Upstream's own bounds first: nothing below 64 KiB, no range that wraps.
    const pengvin_host_api_t* host = pengvin_vise_host();
    if (at < 0x10000u || at + size < at || !host || !host->memory.is_readable)
        return false;
    return host->memory.is_readable(at, size);
}

std::uintptr_t story_tls_block() noexcept
{
    const pengvin_host_api_t* host = pengvin_vise_host();
    if (!host || !host->memory.title_tls_block)
        return 0u;
    return host->memory.title_tls_block();
}

} // namespace vise::core

namespace {

constexpr std::uint32_t kPageNoAccess = 0x01u;
constexpr std::uint32_t kPageReadOnly = 0x02u;
constexpr std::uint32_t kPageReadWrite = 0x04u;
constexpr std::uint32_t kPageWriteCopy = 0x08u;
constexpr std::uint32_t kPageExecute = 0x10u;
constexpr std::uint32_t kPageExecuteRead = 0x20u;
constexpr std::uint32_t kPageExecuteReadWrite = 0x40u;
constexpr std::uint32_t kPageExecuteWriteCopy = 0x80u;
constexpr std::uint32_t kPageGuard = 0x100u;

constexpr std::uint32_t kReadMask =
    kPageReadOnly | kPageReadWrite | kPageWriteCopy |
    kPageExecuteRead | kPageExecuteReadWrite | kPageExecuteWriteCopy;
constexpr std::uint32_t kWriteMask =
    kPageReadWrite | kPageWriteCopy | kPageExecuteReadWrite | kPageExecuteWriteCopy;
constexpr std::uint32_t kExecMask =
    kPageExecute | kPageExecuteRead | kPageExecuteReadWrite | kPageExecuteWriteCopy;

bool range_has_protection(std::uintptr_t at, std::size_t size, std::uint32_t mask, bool fallback_readable) noexcept
{
    if (at < 0x10000u || size == 0u || at > UINTPTR_MAX - size)
        return false;
    if (const pengvin_host_api_t* host = PENGVIN_VISE_HOST_WITH(regions); host && host->regions.query) {
        std::uintptr_t cursor = at;
        const std::uintptr_t end = at + size;
        while (cursor < end) {
            pengvin_memory_region_t region{};
            region.size = sizeof(region);
            if (!host->regions.query(host->regions.ctx, cursor, &region))
                return false;
            if (region.state != PENGVIN_MEM_COMMIT ||
                (region.protect & (kPageGuard | kPageNoAccess)) != 0u ||
                (region.protect & mask) == 0u) {
                return false;
            }
            if (region.region_size == 0u || region.base > UINTPTR_MAX - region.region_size)
                return false;
            const std::uintptr_t region_end = region.base + region.region_size;
            if (region_end <= cursor)
                return false;
            cursor = region_end;
        }
        return true;
    }
    const pengvin_host_api_t* host = pengvin_vise_host();
    if (fallback_readable && host && host->memory.is_readable)
        return host->memory.is_readable(at, size);
    return false;
}

} // namespace

extern "C" {

bool pengvin_vise_memory_readable(std::uintptr_t at, std::size_t size) noexcept
{
    return range_has_protection(at, size, kReadMask, true);
}

bool pengvin_vise_memory_writable(std::uintptr_t at, std::size_t size) noexcept
{
    // On pre-ABI-1.6 hosts without regions.query, callers still run under invoke_guarded.
    if (PENGVIN_VISE_HOST_WITH(regions) != nullptr)
        return range_has_protection(at, size, kWriteMask, false);
    return range_has_protection(at, size, kReadMask, true);
}

bool pengvin_vise_memory_executable(std::uintptr_t at, std::size_t size) noexcept
{
    return range_has_protection(at, size, kExecMask, false);
}

}
