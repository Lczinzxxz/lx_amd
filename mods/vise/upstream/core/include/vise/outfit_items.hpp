#pragma once

// VISE::_GET_OUTFIT_COLLECTION_ITEM: reads one item of an outfit collection
// (MISC::_REQUEST_OUTFIT_COLLECTION and the natives that fill one, such as
// MISC::_COPY_PED_OUTFIT_TO_COLLECTION). The game has natives that add,
// remove and tag-filter a collection's items, but none that lists them, so a
// script can copy a ped's look but cannot tell what is in it. VISE reads the
// game's collection record under the game's own lock instead. The addresses
// come from the profile's hooks.outfit_items (see vise::core::OutfitItemsHook).
//
// Lua: vise.native.call("VISE::_GET_OUTFIT_COLLECTION_ITEM", "i32,i32->u64", collection, index)
//   collection  an outfit collection handle (MISC::_REQUEST_OUTFIT_COLLECTION).
//   index       0 for the first item.
//   Returns the item as "0x<variant, 8 hex digits><item hash, 8 hex digits>",
//   the form MISC::_INSERT_OUTFIT_COLLECTION_ITEM "i32,u64->b" takes back;
//   nil (a zero u64) past the last item, for a negative index and for a handle
//   that is not a live collection. Read from index 0 up until nil.

#include <vise.h>
#include <vise/fault_guard.hpp>
#include <vise/game_call.hpp>
#include <vise/native_registry.hpp>
#include <vise/profile.hpp>

#include <atomic>
#include <cstddef>
#include <cstdint>

namespace vise::core {

inline constexpr uint64_t outfit_collection_item_native_hash = 0x564953454F434931ull; // "VISEOCI1"
inline constexpr const char* outfit_collection_item_native_name = "VISE::_GET_OUTFIT_COLLECTION_ITEM";
inline constexpr uint32_t outfit_collection_item_native_args = 2u;

// The game's collection record (seen in game 1.0.2.1): the number of items is
// a u32 at +0x4C, the items at the address stored at +0x50, each one
// { u32 item hash, u32 variant }.
inline constexpr std::size_t outfit_record_count_offset = 0x4Cu;
inline constexpr std::size_t outfit_record_items_offset = 0x50u;
inline constexpr std::size_t outfit_record_item_size = 8u;
// More items than this means the record is not what it should be: read none.
inline constexpr uint32_t outfit_record_items_max = 1024u;

// The game's functions and lock, at their addresses in the running game (or
// fakes, in tests).
struct OutfitItemsGame {
    // The lock the game holds while it reads or changes a collection record.
    void* lock = nullptr;
    void (VISE_GAME_CALL *enter)(void* lock) = nullptr;
    void (VISE_GAME_CALL *leave)(void* lock) = nullptr;
    // The record of a collection handle, or null when the handle is not live.
    const void* (VISE_GAME_CALL *record)(uint32_t collection) = nullptr;
};

// Fills `out` from a successful locate_code() run of hooks.outfit_items.locate:
// the steps lock, enter, leave and record. False when one is missing.
bool outfit_items_from_located(const LocatorResult& located, OutfitItemsHook& out);

// Fills `out` with the hook's addresses relative to `image_base`. False when
// one is 0 or lies outside the image.
bool resolve_outfit_items(const OutfitItemsHook& hook, uint64_t image_base, uint32_t image_size,
                          OutfitItemsGame& out) noexcept;

// What the native needs at run time; `user` of outfit_collection_item_native.
struct OutfitItemsNative {
    OutfitItemsGame game{};
    // True on a thread where the game's functions may be called (the game
    // script thread). Required.
    bool (*thread_ready)() noexcept = nullptr;
    // Told about a fault in the game code. Optional.
    void (*on_fault)(const void* target, const FaultReport& report) noexcept = nullptr;
    // Set after a fault: the native then refuses every call.
    std::atomic<bool> disabled{false};
    // Optional, and outlives this state: a fault sets it too, and while it is
    // set this state refuses every call as well (one flag for the whole
    // process, as for the other game-calling natives).
    std::atomic<bool>* fault_latch = nullptr;
};

vise_status_t outfit_collection_item_native(void* user, NativeCallContext& ctx) noexcept;

} // namespace vise::core
