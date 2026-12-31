// Regression host for tests/modshop_odr.rs: constructs and destroys vise::core::ModShopRegistry
// inside a canary-guarded buffer to prove this TU and modshop_tables.cpp agree on object layout.

#if !defined(PENGVIN_NATIVE)
#error "modshop_odr_host.cpp must be compiled with PENGVIN_NATIVE"
#endif

#include <vise/modshop_tables.hpp>
#include <vise/timecycle.hpp>
#include <vise/vehicle_durability.hpp>

#include <cstddef>
#include <cstdint>
#include <cstring>
#include <new>
#include <vector>

extern "C" {
__attribute__((weak)) bool pengvin_vise_install_detour(void*, const uint8_t*, size_t, void*, void**) noexcept
{
    return false;
}
__attribute__((weak)) bool pengvin_vise_remove_detour(void*) noexcept
{
    return false;
}
__attribute__((weak)) const char* pengvin_vise_last_detour_refusal() noexcept
{
    return "test-stub";
}
__attribute__((weak)) bool pengvin_vise_title_code(const void*, uint8_t*, size_t) noexcept
{
    return false;
}
}

namespace {

constexpr std::size_t kGuardBytes = 64u;
constexpr uint8_t kCanary = 0xA5u;

bool guard_intact(const uint8_t* p, std::size_t n) noexcept
{
    for (std::size_t i = 0u; i < n; ++i) {
        if (p[i] != kCanary)
            return false;
    }
    return true;
}

} // namespace

extern "C" const char* vise_modshop_odr_test() noexcept
{
    constexpr std::size_t kObjSize = sizeof(vise::core::ModShopRegistry);
    constexpr std::size_t kAlign = alignof(vise::core::ModShopRegistry);
    const std::size_t lead = ((kGuardBytes + kAlign - 1u) / kAlign) * kAlign;
    std::vector<uint8_t> raw(lead + kObjSize + kGuardBytes, kCanary);
    uint8_t* const slot = raw.data() + lead;

    auto* const reg = new (slot) vise::core::ModShopRegistry();

    if (!guard_intact(raw.data(), lead))
        return "leading canary overwritten during ModShopRegistry construction";
    if (!guard_intact(slot + kObjSize, kGuardBytes))
        return "trailing canary overwritten during ModShopRegistry construction (ODR size mismatch)";

    const vise_modshop_api_v1* const api = reg->api();
    if (api == nullptr)
        return "ModShopRegistry::api() returned null";
    if (api->ctx != reg)
        return "ModShopRegistry::api()->ctx does not match constructed object";
    if (api->size != static_cast<uint32_t>(sizeof(vise_modshop_api_v1)))
        return "ModShopRegistry::api()->size mismatch";

    const auto* const api_bytes = reinterpret_cast<const uint8_t*>(api);
    if (api_bytes < slot || api_bytes + sizeof(vise_modshop_api_v1) > slot + kObjSize)
        return "ModShopRegistry::api_table_ lies outside sizeof(ModShopRegistry)";

    reg->~ModShopRegistry();

    if (!guard_intact(raw.data(), lead))
        return "leading canary overwritten during ModShopRegistry destruction";
    if (!guard_intact(slot + kObjSize, kGuardBytes))
        return "trailing canary overwritten during ModShopRegistry destruction";

    return nullptr;
}
