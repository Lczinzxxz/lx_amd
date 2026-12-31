#pragma once

// VISE::_GIVE_ITEM_TO_PED: asks the game to give one inventory item (a weapon,
// for example) to a ped, through WEAPON::_GIVE_WEAPON_TO_PED_WITH_OPTIONS (the
// title's own give-item task, 10 cells) with the current script program's
// vehicle task token and a pinned async task holder. The game queues the give;
// this call only submits it and does not block.
//
// Lua:
//   local ok = vise.native.call("VISE::_GIVE_ITEM_TO_PED", "h,u32,i32->i32",
//                               ped, item_hash, count)
//   -- or with where it goes (cell 4):
//   local ok = vise.native.call("VISE::_GIVE_ITEM_TO_PED", "h,u32,i32,i32->i32",
//                               ped, item_hash, count, fit)
//   ped        the ped's handle (any ped: the player or one a script created)
//   item_hash  the item's 32-bit hash, such as a weapon's
//   count      how many, 1 to 65535 (1 for a weapon)
//   fit        optional, default 2: 0 equip only if that carry slot has room,
//              1 swap and drop the replaced item, 2 swap and remove the
//              replaced item, 3 store without equipping
//   returns    1 when the game took the request, 0 when it did not
//
// The game gives the item a few frames later; read it back on a later tick with
// WEAPON::HAS_PED_GOT_WEAPON (WEAPON::GET_BEST_PED_WEAPON can still return 0
// for an item given this way).
//
// The task native refuses a call without a task token of the calling script,
// and the task it returns must stay pinned until it finishes: a script cannot
// do either itself, so this native does both, as VISE::_CREATE_OBJECT does for
// objects.

#include <vise.h>
#include <vise/fault_guard.hpp>
#include <vise/game_call.hpp>
#include <vise/native_registry.hpp>

#include <array>
#include <atomic>
#include <cstddef>
#include <cstdint>

namespace vise::core {

inline constexpr uint64_t item_give_native_hash = 0x5649534547495631ull; // "VISEGIV1"
inline constexpr const char* item_give_native_name = "VISE::_GIVE_ITEM_TO_PED";
inline constexpr uint32_t item_give_native_min_args = 4u; // ped (2 cells), item, count
inline constexpr uint32_t item_give_native_max_args = 5u; // + fit
inline constexpr uint32_t item_give_default_fit = 2u;     // swap, remove the replaced item
inline constexpr uint32_t item_give_max_count = 65535u;
// WEAPON::_GIVE_WEAPON_TO_PED_WITH_OPTIONS on 1.0.2.1 (handler rva 0x04A87F20).
inline constexpr uint64_t item_give_game_native_hash = 0xF6B90B9A3B4F8493ull;

// What the native needs at run time; `user` of item_give_native.
struct ItemGiveNative {
    // The core's game-native dispatcher: the give goes through it with the
    // current script's vehicle task token. Required.
    NativeRegistry* natives = nullptr;
    // Returns the current script program's vehicle task token, or 0. A give
    // with no token is refused rather than submitted. Required.
    uint32_t (*find_vehicle_task_token)() noexcept = nullptr;
    // True on a thread where the game's functions may be called (the game
    // script thread). Required.
    bool (*thread_ready)() noexcept = nullptr;
    // Pins the async task object the give returns into `holder`, so the
    // collector keeps it alive until the give finishes. Requires a matching
    // collector, completion check and release callback.
    void (VISE_GAME_CALL *pin_task)(void* holder, void* task) = nullptr;
    // Owned and serviced on the script thread. A collector can move a task,
    // so only its handle and owning table survive across ticks.
    struct Holder {
        std::array<uint32_t, 4> words{};
        uintptr_t collector = 0u;
    };
    std::array<Holder, 32> holders{};
    uintptr_t (*collector)() noexcept = nullptr;
    bool (*finished)(uintptr_t collector, uint32_t handle) noexcept = nullptr;
    void (VISE_GAME_CALL *unpin_task)(void*, void*) = nullptr;
    std::atomic<bool> stopping{false};
    std::atomic<std::size_t> pending{0u};
    // Told about a fault in one call ("pin_task", "unpin_task"). Optional.
    void (*on_fault)(const char* step, const void* target,
                     const FaultReport& report) noexcept = nullptr;
    // Set after any fault: the native then refuses every call.
    std::atomic<bool> disabled{false};
};

// Releases the holders of finished gives. Call on the script thread each tick.
void collect_item_tasks(ItemGiveNative& native) noexcept;

vise_status_t item_give_native(void* user, NativeCallContext& ctx) noexcept;

} // namespace vise::core
