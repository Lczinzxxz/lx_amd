#include <vise/vehicle_shop_event.hpp>

namespace vise::core {

void VehicleShopVisits::note(uint32_t vehicle, const uint8_t (&shops)[6]) noexcept
{
    uint64_t types = 0u;
    for (uint32_t i = 0u; i < sizeof(shops); ++i)
        types |= static_cast<uint64_t>(shops[i]) << (i * 8u);
    if (vehicle == 0u || types == 0u)
        return; // not a shop's
    vehicle_ = vehicle;
    shops_ = types;
}

std::string VehicleShopVisits::take(uint64_t now_ms, bool wanted)
{
    if (!wanted)
        vehicle_ = 0u;
    if (vehicle_ == 0u || now_ms < next_ms_)
        return {};
    std::string event = "{\"vehicle\":" + std::to_string(vehicle_) + ",\"shop_types\":[";
    const char* separator = "";
    for (uint32_t type = 0u; type < 48u; ++type) {
        if ((shops_ >> type & 1u) == 0u)
            continue;
        event += separator + std::to_string(type);
        separator = ",";
    }
    event += "]}";
    vehicle_ = 0u;
    next_ms_ = now_ms + 1000u;
    return event;
}

} // namespace vise::core

#if (defined(_WIN32) && defined(_MSC_VER) && defined(_M_X64)) || defined(PENGVIN_NATIVE)
#include <vise/game_call.hpp>
#include <vise/native_items.hpp>
#include <vise/vehicle_mod_shop.hpp>
#include "native_clothing_memory.hpp"

#ifdef _WIN32
#define WIN32_LEAN_AND_MEAN
#include <windows.h>
#else
#include <chrono>
#endif

#include <array>
#include <atomic>

namespace vise::core {
namespace {

inline uint64_t shop_now_ms() noexcept
{
#ifdef _WIN32
    return ::GetTickCount64();
#else
    return static_cast<uint64_t>(std::chrono::duration_cast<std::chrono::milliseconds>(
        std::chrono::steady_clock::now().time_since_epoch()).count());
#endif
}

// _GET_MOD_ITEMS_FOR_SLOT's walk of a vehicle's record: (vehicle, slot, out,
// const u8 shops[6]). Nothing else calls it, so it runs on the script thread.
constexpr uintptr_t list_rva = 0x032ECB40u;
constexpr std::array<uint8_t, 16> list_bytes{0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54,
                                             0x56, 0x57, 0x55, 0x53, 0x48, 0x83, 0xEC, 0x78};
using ListFn = void (VISE_GAME_CALL *)(const uint8_t* vehicle, uint32_t slot, void* out, const uint8_t* shops);

struct State {
    uintptr_t base = 0u;
    uint32_t image_size = 0u;
    VehicleShopEventCheck thread_ready = nullptr;
    VehicleShopEventCheck in_vise_tick = nullptr;
    VehicleShopEventLog log = nullptr;
    JumpHook hook;
    std::atomic<void*> original{nullptr};
    bool hook_tried = false;
    bool stopping = false;
    VehicleShopVisits visits;
};

State* g_state = nullptr; // script thread only

void VISE_GAME_CALL list_detour(const uint8_t* vehicle, uint32_t slot, void* out, const uint8_t* shops)
{
    State& s = *g_state;
    if (!s.in_vise_tick())
        s.visits.note(native_clothing::read<uint32_t>(vehicle + kCatalogEntryKeyOffset),
                      reinterpret_cast<const uint8_t (&)[6]>(*shops));
    if (const auto original = reinterpret_cast<ListFn>(s.original.load(std::memory_order_acquire)))
        original(vehicle, slot, out, shops);
}

void install_hook()
{
    State& s = *g_state;
    s.hook_tried = true;
    s.visits = {}; // one from before a restart
    std::string error;
    const bool ok = native_clothing::install_hook(s.hook, s.original, s.base, s.image_size, list_rva,
                                                  reinterpret_cast<void*>(&list_detour), list_bytes, 6u, error);
    if (s.log)
        s.log(!ok, ok ? "vise:vehicle_shop: hook installed" : ("vise:vehicle_shop: hook refused: " + error).c_str());
}

} // namespace

void start_vehicle_shop_event(uintptr_t image_base, uint32_t image_size, VehicleShopEventCheck thread_ready,
                              VehicleShopEventCheck in_vise_tick, VehicleShopEventLog log) noexcept
{
    try {
        if (!g_state)
            g_state = new State();
    } catch (...) {
        return;
    }
    g_state->base = image_base;
    g_state->image_size = image_size;
    g_state->thread_ready = thread_ready;
    g_state->in_vise_tick = in_vise_tick;
    g_state->log = log;
    g_state->stopping = false;
}

std::string take_vehicle_shop_event(bool subscribed)
{
    if (!g_state || g_state->stopping || !g_state->thread_ready || !g_state->thread_ready())
        return {};
    if (subscribed && !g_state->hook_tried) {
        prepare_native_items();
        install_hook();
    }
    return g_state->visits.take(shop_now_ms(), subscribed);
}

void shutdown_vehicle_shop_event() noexcept
{
    if (!g_state || g_state->stopping)
        return;
    g_state->stopping = true;
    if (!native_clothing::remove_hook(g_state->hook) && g_state->log)
        g_state->log(true, "vise:vehicle_shop: the hook could not be removed");
    g_state->hook_tried = false;
}

} // namespace vise::core
#else
namespace vise::core {
void start_vehicle_shop_event(uintptr_t, uint32_t, VehicleShopEventCheck, VehicleShopEventCheck,
                              VehicleShopEventLog) noexcept {}
std::string take_vehicle_shop_event(bool) { return {}; }
void shutdown_vehicle_shop_event() noexcept {}
} // namespace vise::core
#endif
