#pragma once

// VISE::_SET_ENTITY_CAN_BREAK: lets an entity's breakable pieces break off, or
// not, for any entity the game keeps a fragment instance for: vehicles too.
//
// Lua: vise.native.call("VISE::_SET_ENTITY_CAN_BREAK", "h,b->i32", entity, can_break)
//   entity     any entity's handle (a vehicle, an object, a ped)
//   can_break  false: its pieces (a police car's light bar, for one) stay on;
//              true: the game decides again, as before
//   returns    how many fragment instances were set: the entity's own and one
//              for each attached part that has its own; 0 when it has none.
//              An instance with an unusual break scale (not 1) is left alone
//              when there is no room left to remember that scale.
//
// The game's own PHYSICS::SET_DISABLE_BREAKING, PHYSICS::SET_DISABLE_FRAG_DAMAGE
// and OBJECT::_SET_OBJECT_FRAG_BREAK_SCALE do this for objects only: each
// returns early unless the entity is an object (1.0.2.1: type byte +0x30 == 4
// in 0x0450C800 / 0x0450C7A0, CObjectECS in 0x04C19C70). VEHICLE::
// SET_VEHICLE_CAN_BREAK sets only the first of the three switches. This native
// takes the entity's fragment instance the way those natives do (0x04E258F0:
// for vehicles and peds through their physics component, +0x18) and sets all
// three: the "disable breaking" and "disable frag damage" switches (the
// game's own setters, 0x00A0AA20 and 0x0268C0F0, bits 4 and 6 of +0x1B8 with
// their "set" bits 5 and 7) and the break scale at +0x1D4 (0 = nothing
// breaks; can_break true puts back the value it had before this native set
// it, or 1). It does the same for every part attached to the entity that has
// a fragment instance of its own, as a vehicle's mod items do: those break by
// their own switches, not the vehicle's. A part attached later is not set, so
// call it again after the vehicle changes.

#include <vise.h>
#include <vise/fault_guard.hpp>
#include <vise/native_registry.hpp>

#include <atomic>
#include <cstdint>

namespace vise::core {

inline constexpr uint64_t frag_breaking_native_hash = 0x5649534546524731ull; // "VISEFRG1"
inline constexpr const char* frag_breaking_native_name = "VISE::_SET_ENTITY_CAN_BREAK";
inline constexpr uint32_t frag_breaking_native_args = 3u; // entity (2 cells), can_break

// The fragment instance's switch byte (bit 4: breaking disabled) and break
// scale (float, as OBJECT::_SET_OBJECT_FRAG_BREAK_SCALE writes it).
inline constexpr uint32_t frag_switches_offset = 0x1B8u;
inline constexpr uint32_t frag_break_scale_offset = 0x1D4u;

// The parts attached to the entity that have a fragment instance of their own
// (a vehicle's mod items: a police car's light bar). The instance's cache heads
// a list of the parts' caches (0x02685530 adds one); a cache knows its instance.
inline constexpr uint32_t frag_cache_offset = 0x170u;       // instance -> its cache
inline constexpr uint32_t cache_instance_offset = 0x100u;   // cache -> its instance
inline constexpr uint32_t cache_first_part_offset = 0x488u; // cache -> first part's cache
inline constexpr uint32_t cache_next_part_offset = 0x478u;  // part's cache -> the next part's
// The most parts walked, so a damaged list can't hold the game up.
inline constexpr uint32_t frag_parts_max = 256u;

#if !defined(_WIN32) && (defined(__x86_64__) || defined(__amd64__))
#    define VISE_FRAG_GAME_CALL __attribute__((ms_abi))
#else
#    define VISE_FRAG_GAME_CALL
#endif

// The game functions the native calls, at their addresses in the running game
// (or fakes, in tests).
struct FragBreakingGame {
    // Entity handle (16 bytes, by address) -> the entity, or null.
    void* (VISE_FRAG_GAME_CALL *resolve_entity)(const void* handle) = nullptr;
    // Entity -> its fragment instance, or null.
    void* (VISE_FRAG_GAME_CALL *frag_instance)(void* entity) = nullptr;
    // Fragment instance, disabled: the game's setters.
    void (VISE_FRAG_GAME_CALL *set_disable_breaking)(void* frag, bool disabled) = nullptr;
    void (VISE_FRAG_GAME_CALL *set_disable_frag_damage)(void* frag, bool disabled) = nullptr;
};

// Null when the game's code at the functions used is what 1.0.2.1 has there
// (and `out` is filled in); else why the native is not offered.
const char* resolve_frag_breaking(uintptr_t image_base, FragBreakingGame& out) noexcept;

struct FragBreakingNative {
    FragBreakingGame game{};
    // Told about a fault in a call. Optional.
    void (*on_fault)(const void* target, const FaultReport& report) noexcept = nullptr;
    // When set, a call is refused unless this returns true. The core points it
    // at the game script-thread check; tests leave it null.
    bool (*thread_ready)() noexcept = nullptr;
    // Set after any fault: the native then refuses every call.
    std::atomic<bool> disabled{false};
    // Unusual break scales (not 1) this native replaced, so can_break true can
    // put them back; a scale not found here goes back to 1.
    struct Saved {
        void* frag = nullptr;
        float scale = 1.0f;
    };
    static constexpr std::size_t saved_max = 64u;
    Saved saved[saved_max]{};
};

vise_status_t frag_breaking_native(void* user, NativeCallContext& ctx) noexcept;

} // namespace vise::core
