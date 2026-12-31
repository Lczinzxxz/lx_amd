#include <vise/vehicle_fit_guard.hpp>

#include <vise/call_hook.hpp>
#include <vise/fault_guard.hpp>
#include <vise/game_call.hpp>

#if defined(PENGVIN_NATIVE)
#include "call_site_hook.hpp"
#include "pengvin_host.hpp"
#endif

#include <atomic>

namespace vise::core {
namespace {

// invoke_guarded needs SEH on Windows, which only MSVC-compatible compilers have.
#if defined(_WIN32) && !defined(_MSC_VER)
constexpr bool catches_faults = false;
#else
constexpr bool catches_faults = true;
#endif

using FitsFn = bool (VISE_GAME_CALL *)(void* vehicle, std::uint32_t model, std::uint32_t flags);

std::atomic<void*> g_fits{nullptr};
std::atomic<std::uint32_t> g_faults{0u};

std::atomic<void*> g_component{nullptr};

const void* VISE_GAME_CALL component_or_empty(std::uint32_t id)
{
    using Lookup = const void* (VISE_GAME_CALL *)(std::uint32_t);
    const auto lookup = reinterpret_cast<Lookup>(g_component.load(std::memory_order_acquire));
    if (const auto* component = lookup(id))
        return component;
    // The verified test at +0x2144B3D reads bit 2 of byte 0x3C0. Clear
    // skips the list walk and returns the predicate's default true result.
    static constexpr std::array<std::uint8_t, 0x3C1> empty{};
    return empty.data();
}

struct FitsCall {
    FitsFn fn = nullptr;
    void* vehicle = nullptr;
    std::uint32_t model = 0u;
    std::uint32_t flags = 0u;
    bool result = false;
};

void fits_thunk(void* user)
{
    auto& call = *static_cast<FitsCall*>(user);
    call.result = call.fn(call.vehicle, call.model, call.flags);
}

bool VISE_GAME_CALL fits_or_faults(void* vehicle, std::uint32_t model, std::uint32_t flags)
{
    FitsCall call{reinterpret_cast<FitsFn>(g_fits.load(std::memory_order_acquire)), vehicle, model,
                  flags, false};
    if (invoke_guarded(fits_thunk, &call).faulted) {
        g_faults.fetch_add(1u, std::memory_order_relaxed);
        return false;
    }
    return call.result;
}

} // namespace

bool install_vehicle_fit_guard(void* site, const std::array<std::uint8_t, 5>& expected_call,
                               std::string* out_error)
{
    if constexpr (!catches_faults) {
        if (out_error)
            out_error->assign("this build of VISE cannot catch faults");
        return false;
    } else {
#if defined(PENGVIN_NATIVE)
        const auto* host = pengvin_vise_host();
        if (!host || !site || reinterpret_cast<uintptr_t>(site) < host->title_base) {
            if (out_error)
                out_error->assign("PengVIn host unavailable");
            return false;
        }
        const uint32_t rva = static_cast<uint32_t>(reinterpret_cast<uintptr_t>(site) - host->title_base);
        const auto err = vise_port::install_call_site(
            host->memory, host->hooks, host->title_base,
            vise_port::CallSiteSpec{rva, expected_call, reinterpret_cast<void*>(&fits_or_faults), &g_fits});
        if (err != vise_port::CallSiteError::none) {
            if (out_error)
                out_error->assign(vise_port::call_site_error_text(err));
            return false;
        }
        return true;
#else
        // Never destroyed: the title may be in the detour while the process ends.
        static CallHook& hook = *new CallHook();
        return hook.install(site, reinterpret_cast<void*>(&fits_or_faults), expected_call, g_fits,
                            out_error);
#endif
    }
}

bool install_ped_component_guard(void* site, const std::array<std::uint8_t, 5>& expected_call,
                                 std::string* out_error)
{
#if defined(PENGVIN_NATIVE)
    const auto* host = pengvin_vise_host();
    if (!host || !site || reinterpret_cast<uintptr_t>(site) < host->title_base) {
        if (out_error)
            out_error->assign("PengVIn host unavailable");
        return false;
    }
    const uint32_t rva = static_cast<uint32_t>(reinterpret_cast<uintptr_t>(site) - host->title_base);
    const auto err = vise_port::install_call_site(
        host->memory, host->hooks, host->title_base,
        vise_port::CallSiteSpec{rva, expected_call, reinterpret_cast<void*>(&component_or_empty), &g_component});
    if (err != vise_port::CallSiteError::none) {
        if (out_error)
            out_error->assign(vise_port::call_site_error_text(err));
        return false;
    }
    return true;
#else
    static CallHook& hook = *new CallHook();
    return hook.install(site, reinterpret_cast<void*>(&component_or_empty), expected_call,
                        g_component, out_error);
#endif
}

std::uint32_t vehicle_fit_faults() noexcept
{
    return g_faults.load(std::memory_order_relaxed);
}

} // namespace vise::core
