#pragma once

// VISE::_LOAD_OUTFIT_COLLECTION: asks the game to load the look of an outfit
// collection (MISC::_REQUEST_OUTFIT_COLLECTION and the natives that fill one,
// such as MISC::_COPY_PED_BASE_OUTFIT_TO_COLLECTION). Until a collection is
// loaded, MISC::_GET_APPEARANCE_OF_OUTFIT_COLLECTION gives the game's empty
// default instead of a request for the collection's look, so nothing can put
// the clothes on a ped. The game's scripts load collections through a script
// task (MISC::FILL_OUTFIT_COLLECTION_WITH_FILTER_ASYNC), which a mod script
// has no way to wait on; VISE calls the game function that task ends in
// instead. Its address comes from the profile's hooks.outfit_collections (see
// vise::core::OutfitCollectionsHook).
//
// Lua: vise.native.call("VISE::_LOAD_OUTFIT_COLLECTION", "i32->b", collection)
//   collection  an outfit collection handle (MISC::_REQUEST_OUTFIT_COLLECTION).
//   Returns true when the game took the request; false for a handle that is
//   not a live, filled collection. Then, on later ticks:
//     MISC::_GET_APPEARANCE_OF_OUTFIT_COLLECTION "i32->h"   the request (12
//       bytes, carried as a 16-byte "h" value)
//     MISC::_HAS_OUTFIT_REQUEST_LOADED "h->b"               poll until true
//     INVENTORY::_APPLY_INVENTORY_ITEM_TO_PED "h,h,b->b"    (ped, request,
//       false) dresses the ped (named APPLY_OUTFIT_REQUEST_TO_PED elsewhere)
//   and MISC::_RELEASE_OUTFIT_COLLECTION once the ped is dressed: releasing
//   the collection drops its request.

#include <vise.h>
#include <vise/fault_guard.hpp>
#include <vise/game_call.hpp>
#include <vise/native_registry.hpp>
#include <vise/profile.hpp>

#include <atomic>
#include <cstdint>

namespace vise::core {

inline constexpr uint64_t outfit_collection_load_native_hash = 0x564953454F434C31ull; // "VISEOCL1"
inline constexpr const char* outfit_collection_load_native_name = "VISE::_LOAD_OUTFIT_COLLECTION";
inline constexpr uint32_t outfit_collection_load_native_args = 1u;
// Who asks, in the game's terms: the value the game's own script-side loads
// pass (seen in game 1.0.2.1).
inline constexpr uint8_t outfit_collection_load_owner = 6u;

// The game function the native calls, at its address in the running game (or
// a fake, in tests): (collection, owner, on loaded, on failed) -> taken. The
// two callbacks are 32-byte delegates the game copies; all zero means none.
struct OutfitCollectionsGame {
    bool (VISE_GAME_CALL *request)(uint32_t collection, uint8_t owner, const void* on_loaded,
                    const void* on_failed) = nullptr;
};

// Fills `out` from a successful locate_code() run of
// hooks.outfit_collections.locate: `request` from the step of that name.
// False when it has no step.
bool outfit_collections_from_located(const LocatorResult& located, OutfitCollectionsHook& out);

// Fills `out` with the hook's address relative to `image_base`. False when it
// is 0 or lies outside the image.
bool resolve_outfit_collections(const OutfitCollectionsHook& hook, uint64_t image_base,
                                uint32_t image_size, OutfitCollectionsGame& out) noexcept;

// What the native needs at run time; `user` of outfit_collection_load_native.
struct OutfitCollectionsNative {
    OutfitCollectionsGame game{};
    // True on a thread where the game's functions may be called (the game
    // script thread). Required.
    bool (*thread_ready)() noexcept = nullptr;
    // Told about a fault in the game function. Optional.
    void (*on_fault)(const void* target, const FaultReport& report) noexcept = nullptr;
    // Set after a fault: the native then refuses every call.
    std::atomic<bool> disabled{false};
    // Optional, and outlives this state: a fault sets it too, and while it is
    // set this state refuses every call as well. The core points it at one
    // flag for the whole process, so a vise_core_shutdown() and a new
    // vise_core_bootstrap() inside the same game keep a faulted native off.
    std::atomic<bool>* fault_latch = nullptr;
};

vise_status_t outfit_collection_load_native(void* user, NativeCallContext& ctx) noexcept;

} // namespace vise::core
