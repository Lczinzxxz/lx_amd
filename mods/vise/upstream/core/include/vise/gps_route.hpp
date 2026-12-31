#pragma once

// VISE::_START_GPS_ROUTE: a route in one of the game's GPS slots, drawn like a
// mission's (own colour, not the player's waypoint), to a point or an entity.
//
// VISE::_START_GPS_ROUTE_TO_BLIP: the same to a blip, the way the title's own
// missions route.
//
// The title draws the distance at a blip, on the compass and under its mark in
// the world, when that blip is the target of the route in GPS slot 1 (or the
// player's own destination). A route to a point or an entity has no blip, so
// _START_GPS_ROUTE shows no distance in any slot (see docs/gps-route.md).
//
// Lua:
//   local dispatched = vise.native.call("VISE::_START_GPS_ROUTE", "i32,u32,u32,v3,h->i32",
//                               slot, colour, flags, x, y, z, entity)
//   slot     the GPS slot (0..255); stop it with PATH::_STOP_ROUTE_IN_GPS_SLOT
//   colour   a HUD colour hash (COLOR_OBJECTIVE 0x0490DEB3 is a mission's pink);
//            0 keeps the game's default
//   flags    the params' flag word (title scripts pass 1, 4, 9 or 11); 0 keeps
//            the default
//   x, y, z  the target point, used when `entity` is all zero or gone
//   entity   a 16-byte entity handle the route follows, or 16 zero bytes
//   returns  1 when the game start call completes and 0 if the bridge could
//            not complete either game call. The game supplies no route status.
//            Luau raises an error for an invalid slot or a missing VISE bridge.
//
//   local dispatched = vise.native.call("VISE::_START_GPS_ROUTE_TO_BLIP", "i32,u32,u32,i32->i32",
//                               slot, colour, flags, blip)
//   blip     the blip's id, not 0. The route's end follows the blip when it moves.
//   the rest as above
//
// PATH::_START_SCRIPTED_GPS_ROUTE takes a reference to a script struct whose
// target is a typed script object (its header points at a type descriptor
// with the type's hash at +0x10). Luau cannot build either, so this native
// fills the params through PATH::_INIT_SCRIPTED_GPS_ROUTE_PARAMS and hands the
// game a target object of the "point or entity" or the "blip" type. The game
// copies the target while starting the route, so nothing here has to outlive
// the call.

#include <vise.h>
#include <vise/native_registry.hpp>

#include <cstdint>

namespace vise::core {

inline constexpr uint64_t gps_route_native_hash = 0x5649534547505331ull; // "VISEGPS1"
inline constexpr const char* gps_route_native_name = "VISE::_START_GPS_ROUTE";
inline constexpr uint32_t gps_route_native_args = 7u; // slot, colour, flags, v3, handle

inline constexpr uint64_t gps_route_to_blip_native_hash = 0x5649534547505332ull; // "VISEGPS2"
inline constexpr const char* gps_route_to_blip_native_name = "VISE::_START_GPS_ROUTE_TO_BLIP";
inline constexpr uint32_t gps_route_to_blip_native_args = 4u; // slot, colour, flags, blip

inline constexpr uint64_t gps_route_init_params_hash = 0x899A7A8AEDA43CE7ull;
inline constexpr uint64_t gps_route_start_hash = 0x4099BB3CF947ADCEull;
// The target kind PATH::_START_SCRIPTED_GPS_ROUTE reads as a point at +0x08
// and an entity handle at +0x18 (1.0.2.1, body at RVA 0x03C22860).
inline constexpr uint64_t gps_route_target_point_or_entity_type = 0x97EAD593B2EF6F44ull;
// The target kind it reads as a blip id at +0x08 and a flag word at +0x0C
// (handled at RVA 0x03C22AB1).
inline constexpr uint64_t gps_route_target_blip_type = 0x9AC0DF4C4726D556ull;
// The flag word the title's mission script passes: bit 0 takes the route's end
// from the blip at every update (without it there is no end point), bit 2
// reports a blip that is gone.
inline constexpr uint32_t gps_route_target_blip_flags = 5u;

struct GpsRouteNative {
    NativeRegistry* natives = nullptr;
};

vise_status_t gps_route_native(void* user, NativeCallContext& ctx) noexcept;
vise_status_t gps_route_to_blip_native(void* user, NativeCallContext& ctx) noexcept;

} // namespace vise::core
