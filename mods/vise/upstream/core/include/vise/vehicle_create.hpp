#pragma once

// VISE::_CREATE_VEHICLE: puts a vehicle of any model in the world. The game's
// own create native (VEHICLE::_CREATE_VEHICLE_FROM_SETUP_ASYNC) hands back a
// script task that a mod script has no way to make or wait on, so VISE submits
// the request that native ends in instead: the game's vehicle create queue,
// with no script task and no callbacks. Its address comes from the profile's
// hooks.vehicle_create (see vise::core::VehicleCreateHook).
//
// Lua: vise.native.call("VISE::_CREATE_VEHICLE", "u64,v3,f32->i32",
//                       model, x, y, z, heading)
//   model    the vehicle's 64-bit model hash, loaded first
//            (STREAMING::REQUEST_MODEL, then STREAMING::HAS_MODEL_LOADED).
//   x, y, z  where it goes.
//   heading  which way it faces, in radians.
//   Returns 1 when the game took the request, 0 when its queue was busy (try
//   again on a later tick) and -1 when it refused the request (for example a
//   model that is not a vehicle, or a position outside the world). The vehicle
//   appears on a later tick, and the native gives no handle: find it near the
//   position by its model (ENTITY::GET_ENTITY_MODEL).

#include <vise.h>
#include <vise/fault_guard.hpp>
#include <vise/game_call.hpp>
#include <vise/native_registry.hpp>
#include <vise/profile.hpp>
#include <vise/spawn_intercept.hpp>

#include <atomic>
#include <cstddef>
#include <cstdint>

namespace vise::core {

inline constexpr uint64_t vehicle_create_native_hash = 0x5649534543525631ull; // "VISECRV1"
inline constexpr const char* vehicle_create_native_name = "VISE::_CREATE_VEHICLE";
// Cells: the model, the position (two cells: x | y << 32, then z), the heading.
inline constexpr uint32_t vehicle_create_native_args = 4u;

// What the game's submit writes to its status (seen in game 1.0.2.1).
inline constexpr int32_t vehicle_create_status_taken = 5;
inline constexpr int32_t vehicle_create_status_busy = 1;
inline constexpr uint32_t vehicle_create_no_request = 0xFFFFFFFFu;
// The submit reads a table of 12 callback pointers; all zero means none.
inline constexpr std::size_t vehicle_create_callback_bytes = 12u * sizeof(void*);

struct alignas(16) VehicleCreatePosition {
    float x = 0.0f;
    float y = 0.0f;
    float z = 0.0f;
    float pad = 0.0f;
};
static_assert(sizeof(VehicleCreatePosition) == 16);

// The request the game's create queue takes (0xC0 bytes in game 1.0.2.1).
// VISE fills only the fields below the comment lines that say so; the rest stay
// zero, as the game's own requests for a plain vehicle have them.
struct alignas(16) VehicleCreateRequest {
    uint64_t model = 0u;              // +0x00 64-bit model hash
    uint32_t random_type = 0u;        // +0x08 0: the model given
    uint32_t reserved0 = 0u;          // +0x0C
    void* variation = nullptr;        // +0x10 none
    uint32_t variation_hash = 0u;     // +0x18
    int32_t region = 0;               // +0x1C -1: the default
    VehicleCreatePosition position{}; // +0x20
    float heading = 0.0f;             // +0x30 radians
    float ground_offset = 0.0f;       // +0x34
    uint8_t flags[0x18]{};            // +0x38 two set: +0x3A and +0x45
    float tuning = 0.0f;              // +0x50
    float placement_radius = 0.0f;    // +0x54 3 m
    uint64_t reserved1 = 0u;          // +0x58
    uint32_t mod_capacity = 0u;       // +0x60 9: room in inline_mods
    uint32_t mod_count = 0u;          // +0x64 none
    uint32_t* mods = nullptr;         // +0x68 inline_mods
    uint32_t inline_mods[9]{};        // +0x70
    uint32_t reserved2[3]{};          // +0x94
    VehicleCreatePosition rotation{}; // +0xA0
    uint32_t script_hash = 0u;        // +0xB0
    int32_t source_index = 0;         // +0xB4 -1: none
    float extra_tuning = 0.0f;        // +0xB8
    uint32_t reserved3 = 0u;          // +0xBC
};
static_assert(sizeof(VehicleCreateRequest) == 0xC0);
static_assert(offsetof(VehicleCreateRequest, position) == 0x20);
static_assert(offsetof(VehicleCreateRequest, heading) == 0x30);
static_assert(offsetof(VehicleCreateRequest, flags) == 0x38);
static_assert(offsetof(VehicleCreateRequest, placement_radius) == 0x54);
static_assert(offsetof(VehicleCreateRequest, mod_capacity) == 0x60);
static_assert(offsetof(VehicleCreateRequest, mods) == 0x68);
static_assert(offsetof(VehicleCreateRequest, inline_mods) == 0x70);
static_assert(offsetof(VehicleCreateRequest, rotation) == 0xA0);
static_assert(offsetof(VehicleCreateRequest, source_index) == 0xB4);

// The game function the native calls, at its address in the running game (or
// a fake, in tests): (request, callbacks, status) -> request id. A request the
// game took has status vehicle_create_status_taken and an id other than
// vehicle_create_no_request.
struct VehicleCreateGame {
    uint32_t (VISE_GAME_CALL *submit)(VehicleCreateRequest* request, const void* callbacks,
                                      int32_t* status) = nullptr;
};

// Fills `out` from a successful locate_code() run of
// hooks.vehicle_create.locate: `submit` from the step of that name. False
// when it has no step.
bool vehicle_create_from_located(const LocatorResult& located, VehicleCreateHook& out);

// Fills `out` with the hook's address relative to `image_base`. False when it
// is 0 or lies outside the image.
bool resolve_vehicle_create(const VehicleCreateHook& hook, uint64_t image_base,
                            uint32_t image_size, VehicleCreateGame& out) noexcept;

// What the native needs at run time; `user` of vehicle_create_native.
struct VehicleCreateNative {
    VehicleCreateGame game{};
    // True on a thread where the game's functions may be called (the game
    // script thread). Required.
    bool (*thread_ready)() noexcept = nullptr;
    // Told about a fault in the game function. Optional.
    void (*on_fault)(const void* target, const FaultReport& report) noexcept = nullptr;
    // Optional spawn filter / interception registry. When attached, VISE::_CREATE_VEHICLE
    // evaluates registered filters before submitting and can block or substitute model_hash.
    SpawnInterceptor* interceptor = nullptr;
    // Set after a fault: the native then refuses every call.
    std::atomic<bool> disabled{false};
};

vise_status_t vehicle_create_native(void* user, NativeCallContext& ctx) noexcept;

} // namespace vise::core
