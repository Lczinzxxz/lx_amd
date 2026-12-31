#pragma once

// GET_CLOSEST_VEHICLE asks a function of the title's for each vehicle near the
// place whether it fits (model and flags). A vehicle that is just being made or
// taken away has not all its parts, and that function reads through a null
// pointer there: seen at +0x4AAD51E and +0x4AAD563 while the world loads, and
// at +0x4BEBB60 in play. Whoever invokes the native can catch the fault, but the
// title's lock on its vehicles then stays taken, and the title stops for good.
//
// The function only reads, so a fault in it can be caught right there and
// answered with "does not fit", which its caller handles anyway.

#include <array>
#include <cstdint>
#include <string>

namespace vise::core {

// Build 1.0.2.1: the one call of that function in the title's search, and its
// bytes (they name the function at +0x4AAD3A0).
inline constexpr std::uint32_t vehicle_fit_call_rva_1021 = 0x04AB3863u;
inline constexpr std::array<std::uint8_t, 5> vehicle_fit_call_1021 = {0xE8u, 0x38u, 0x9Bu, 0xFFu,
                                                                      0xFFu};

// Hooks the call at `site`. Refused where the bytes there differ, and in builds
// that cannot catch a fault. The hook stays for the process's life.
bool install_vehicle_fit_guard(void* site, const std::array<std::uint8_t, 5>& expected_call,
                               std::string* out_error = nullptr);

// IS_PED_ON_FOOT reads the result of its component lookup unconditionally.
// Only this call may substitute an empty list for a missing component.
bool install_ped_component_guard(void* site, const std::array<std::uint8_t, 5>& expected_call,
                                 std::string* out_error = nullptr);

// Vehicles that counted as not fitting because of a fault.
std::uint32_t vehicle_fit_faults() noexcept;

} // namespace vise::core
