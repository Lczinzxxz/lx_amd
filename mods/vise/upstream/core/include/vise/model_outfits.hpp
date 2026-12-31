#pragma once

// VISE::_REQUEST_MODEL_OUTFIT: asks the game to load one of the outfits a ped
// model comes with (the outfit a ped of that model can wear, such as the
// uniform of a police model), without a ped of that model in the world. The
// game's own way, MISC::_REQUEST_OUTFIT_FROM_MODEL, is a script task a mod
// script has no way to wait on; VISE does what that native does before its
// task starts, and hands back the outfit request the task would have waited
// on. It is to a model's outfits what MISC::_REQUEST_OUTFIT_PRELOAD is to the
// game's preset outfits. The addresses come from the profile's
// hooks.model_outfits (see vise::core::ModelOutfitsHook).
//
// While the request is held, the clothes of that outfit stay loaded: an
// outfit collection then takes them (MISC::_INSERT_OUTFIT_COLLECTION_ITEM),
// which it refuses for clothes the game has not loaded, so a mod can dress a
// ped in parts of that outfit (VISE::_LOAD_OUTFIT_COLLECTION).
//
// Lua: vise.native.call("VISE::_REQUEST_MODEL_OUTFIT", "u64,u32->h", model, outfit)
//   model   the ped model's 64-bit hash ("0x..." string or number).
//   outfit  the outfit's 32-bit hash, one of the model's own outfits (what
//           PED::_GET_EQUIPPED_OUTFIT_FOR_PED gives for a ped of that model).
//   Returns the outfit request (12 bytes, carried as a 16-byte "h" value), or
//   16 zero bytes when the model is not known, the outfit is not one of its
//   outfits, or the game refused the request. Then, on later ticks:
//     MISC::_HAS_OUTFIT_REQUEST_LOADED "h->b"   poll until true
//     MISC::_RELEASE_OUTFIT_REQUEST "h->"       once the outfit is not needed
//   Every request that was not refused must be released: until then the
//   game keeps that outfit's clothes in memory.

#include <vise.h>
#include <vise/fault_guard.hpp>
#include <vise/game_call.hpp>
#include <vise/native_registry.hpp>
#include <vise/profile.hpp>

#include <atomic>
#include <cstddef>
#include <cstdint>

namespace vise::core {

inline constexpr uint64_t model_outfit_request_native_hash = 0x564953454D4F5231ull; // "VISEMOR1"
inline constexpr const char* model_outfit_request_native_name = "VISE::_REQUEST_MODEL_OUTFIT";
inline constexpr uint32_t model_outfit_request_native_args = 2u; // model, outfit
// Who asks, in the game's terms: the value MISC::_REQUEST_OUTFIT_FROM_MODEL's
// task and MISC::_REQUEST_OUTFIT_PRELOAD pass (seen in game 1.0.2.1).
inline constexpr uint8_t model_outfit_request_owner = 6u;

// A model's list of outfits, as the game keeps it (game 1.0.2.1): a count at
// +4 and a pointer at +8 to that many entries of `model_outfit_entry_size`
// bytes, each starting with the outfit's 32-bit hash. The profile's code
// pattern for the game's own native matches the instructions that read it.
inline constexpr std::size_t model_outfit_list_count_offset = 4u;
inline constexpr std::size_t model_outfit_list_entries_offset = 8u;
inline constexpr std::size_t model_outfit_entry_size = 0x20u;
// A longer list is taken for a misread, not searched.
inline constexpr uint32_t model_outfit_list_max = 4096u;
// What the game reads of an outfit id and of an outfit request.
inline constexpr std::size_t model_outfit_request_size = 12u;

// The game functions the native calls, at their addresses in the running game
// (or fakes, in tests).
struct ModelOutfitsGame {
    // (model) -> the model's list of outfits, or null for a model the game
    // does not know.
    const void* (VISE_GAME_CALL *outfits)(uint64_t model) = nullptr;
    // (out, model, outfit) -> out: writes the 12-byte id of one of the
    // model's outfits.
    void* (VISE_GAME_CALL *outfit_id)(void* out, uint64_t model, uint32_t outfit) = nullptr;
    // (out, id, owner, context, two callback delegates): asks for the outfit
    // `id` names and writes the request to `out`: the id itself when the game
    // took it, the game's empty request when it did not. `context` is 16
    // bytes and each delegate 32 bytes; all zero means none.
    void (VISE_GAME_CALL *request)(void* out, const void* id, uint8_t owner, const void* context,
                    const void* on_loaded, const void* on_failed) = nullptr;
};

// Fills `out` from a successful locate_code() run of
// hooks.model_outfits.locate: `outfits`, `outfit_id` and `request` from the
// steps of those names. False when one is missing.
bool model_outfits_from_located(const LocatorResult& located, ModelOutfitsHook& out);

// Fills `out` with the hook's addresses relative to `image_base`. False when
// one is 0 or lies outside the image.
bool resolve_model_outfits(const ModelOutfitsHook& hook, uint64_t image_base, uint32_t image_size,
                           ModelOutfitsGame& out) noexcept;

// What the native needs at run time; `user` of model_outfit_request_native.
struct ModelOutfitsNative {
    ModelOutfitsGame game{};
    // True on a thread where the game's functions may be called (the game
    // script thread). Required.
    bool (*thread_ready)() noexcept = nullptr;
    // Told about a fault in the game's functions. Optional.
    void (*on_fault)(const void* target, const FaultReport& report) noexcept = nullptr;
    // Set after a fault: the native then refuses every call.
    std::atomic<bool> disabled{false};
    // Optional, and outlives this state: a fault sets it too, and while it is
    // set this state refuses every call as well (see OutfitCollectionsNative).
    std::atomic<bool>* fault_latch = nullptr;
};

vise_status_t model_outfit_request_native(void* user, NativeCallContext& ctx) noexcept;

} // namespace vise::core
