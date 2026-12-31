#pragma once
// The host event for a vehicle at one of the game's mod shops:
//     vise:vehicle_shop {"vehicle":4233198284,"shop_types":[2,11,16]}
// `vehicle` is joaat("<model>_base_spec"); the shop sells the parts and kits of
// any of `shop_types` (its own type and two that all have, 11 and 16).
//
// The game asks for lists of a vehicle's parts as soon as a shop's garage door
// opens for it. Those lists are hooked while a plugin wants the event.
#include <cstdint>
#include <string>
#include <string_view>

namespace vise::core {

inline constexpr std::string_view kVehicleShopEvent = "vise:vehicle_shop";

// Turns the lists asked for into events, at most one a second.
class VehicleShopVisits {
public:
    // A list of the vehicle's parts was asked for, sold at any of `shops`.
    void note(uint32_t vehicle, const uint8_t (&shops)[6]) noexcept;
    // The event that is due, for the latest list; empty if none is. Not
    // `wanted`: forgets the list.
    std::string take(uint64_t now_ms, bool wanted = true);

private:
    uint32_t vehicle_ = 0u; // 0 = nothing asked for since the last event
    uint64_t shops_ = 0u;   // a bit for each type
    uint64_t next_ms_ = 0u;
};

using VehicleShopEventCheck = bool (*)() noexcept;
using VehicleShopEventLog = void (*)(bool warn, const char* line);

// `in_vise_tick`: whether plugins are running. Lists they ask for are not a visit.
void start_vehicle_shop_event(uintptr_t image_base, uint32_t image_size, VehicleShopEventCheck thread_ready,
                              VehicleShopEventCheck in_vise_tick, VehicleShopEventLog log) noexcept;
// The event that is due, empty if none is. Call on the game script thread each
// tick, with whether a plugin subscribes to it. The first time one does, this
// installs the hook, and those for adding kits, so that the game doesn't stop
// for them once the player is at a shop.
std::string take_vehicle_shop_event(bool subscribed);
void shutdown_vehicle_shop_event() noexcept;

} // namespace vise::core
