#pragma once

// VISE::_SET_TIMECYCLE_VAR_OVERRIDE, VISE::_CLEAR_TIMECYCLE_VAR_OVERRIDE and
// VISE::_GET_TIMECYCLE_VAR: hold one timecycle variable (one of the values the
// game's timecycle gives each frame: the vignette's strength, the weather's
// colour grade, fog, bloom and so on) at a mod's own value, give it back, and
// read the value the game gave it.
//
// Each frame the game copies the weather's values into one array of floats,
// one per variable, then applies the timecycle modifiers on top (the scripts'
// SET_TIMECYCLE_MODIFIER among them). VISE hooks the function that applies the
// modifiers (a vise::core::NearHook on hooks.timecycle_vars.update) and, once
// it returns, writes each override into the array, so an override holds over
// every modifier. The next frame starts again from the weather's values, so a
// cleared override is gone from the next frame on.
//
// A variable is named by the joaat hash of its name as the game's timecycle
// files spell it, e.g. postfx_vignette_intensity. VISE finds its place in the
// array through the game's own name table, which pairs each name hash with
// that place. The addresses come from the profile's hooks.timecycle_vars (see
// vise::core::TimecycleVarsHook).
//
// Lua:
//   vise.native.call("VISE::_SET_TIMECYCLE_VAR_OVERRIDE", "u32,f32->b", var, value)
//     var    the joaat hash of the variable's name (vise.joaat).
//     value  a finite float.
//     true when the variable exists and holds `value` from the next frame on.
//     Setting it again replaces the value. false when the variable does not
//     exist or timecycle_max_overrides variables already have one (a cleared
//     variable keeps its place until the next frame).
//   vise.native.call("VISE::_CLEAR_TIMECYCLE_VAR_OVERRIDE", "u32->b", var)
//     gives the variable back to the game; true when it had an override.
//   vise.native.call("VISE::_GET_TIMECYCLE_VAR", "u32->f32", var)
//     the value the game gave the variable in the last frame, before any
//     override; NaN when the variable does not exist.
// Overrides stay until a script clears them or the game exits, whichever script
// set them: a script clears its own.

#include <vise.h>
#include <vise/fault_guard.hpp>
#include <vise/native_registry.hpp>
#include <vise/profile.hpp>

#include <array>
#include <atomic>
#include <cstddef>
#include <cstdint>
#include <mutex>
#include <vector>

namespace vise::core {

inline constexpr uint64_t timecycle_var_set_native_hash = 0x5649534554435631ull;   // "VISETCV1"
inline constexpr uint64_t timecycle_var_clear_native_hash = 0x5649534554435630ull; // "VISETCV0"
inline constexpr uint64_t timecycle_var_get_native_hash = 0x5649534554435647ull;   // "VISETCVG"
inline constexpr const char* timecycle_var_set_native_name = "VISE::_SET_TIMECYCLE_VAR_OVERRIDE";
inline constexpr const char* timecycle_var_clear_native_name =
    "VISE::_CLEAR_TIMECYCLE_VAR_OVERRIDE";
inline constexpr const char* timecycle_var_get_native_name = "VISE::_GET_TIMECYCLE_VAR";
inline constexpr uint32_t timecycle_var_set_native_args = 2u;
inline constexpr uint32_t timecycle_var_clear_native_args = 1u;
inline constexpr uint32_t timecycle_var_get_native_args = 1u;
inline constexpr std::size_t timecycle_max_overrides = 64u;
// The most entries VISE reads from the game's name table (1,407 in game
// 1.0.2.1); a larger count is taken as a table that isn't there.
inline constexpr uint32_t timecycle_max_vars = 8192u;

// One entry of the game's name table.
struct TimecycleVarName {
    uint32_t hash;  // joaat of the variable's name
    uint32_t index; // its place in the frame's array
};
static_assert(sizeof(TimecycleVarName) == 8u);

// The game data the natives use, at their addresses in the running game (or
// fakes, in tests).
struct TimecycleVarsGame {
    // The frame's array of variables: one float each, by index.
    float* frame = nullptr;
    // How many floats VISE may touch from `frame` on: up to the image's end.
    uint32_t frame_capacity = 0u;
    // Data: a pointer to the name table, and its entry count (16 bits).
    TimecycleVarName* const* names = nullptr;
    const uint16_t* name_count = nullptr;
};

// Fills `out` from a successful locate_code() run of `hook.locate`: each
// address field from the step of the same name; `update_move_len` and
// `update_prologue` come from `hook` itself. False when a field has no step or
// the "update" step's pattern does not start with update_move_len literal
// bytes.
bool timecycle_vars_from_located(const LocatorResult& located, const TimecycleVarsHook& hook,
                                 TimecycleVarsHook& out);

// Fills `out` with the hook's data addresses relative to `image_base`. False
// when any of them is 0, lies outside the image, or `frame` is not 4-byte
// aligned.
bool resolve_timecycle_vars(const TimecycleVarsHook& hook, uint64_t image_base,
                            uint32_t image_size, TimecycleVarsGame& out) noexcept;

// What the natives and the frame hook share; `user` of the natives.
struct TimecycleVarsNative {
    TimecycleVarsGame game{};
    // True on a thread where the game's data may be read (the game script
    // thread). Required.
    bool (*thread_ready)() noexcept = nullptr;
    // Told about a fault while reading the name table. Optional.
    void (*on_fault)(const void* target, const FaultReport& report) noexcept = nullptr;
    // Set after any fault: the natives then refuse every call.
    std::atomic<bool> disabled{false};
    // Optional latch that outlives this state (one for the whole process): set
    // on a fault like `disabled`, and checked on every call, so the natives of
    // a core started again in the same game stay off after a fault.
    std::atomic<bool>* fault_latch = nullptr;

    // Each slot holds 0 (free) or (value bits << 32) | (index + 1), stored in
    // one atomic write so the frame hook never sees half of a change. A
    // cleared override also has bit 31 set (releasing): the frame still has
    // its value until the game's next update, so the slot stays, and GET
    // answers with game_bits, until the frame hook has saved the game's own
    // value of the next frame and frees it.
    std::array<std::atomic<uint64_t>, timecycle_max_overrides> slots{};
    // The value the game gave each slot's variable in the last frame.
    std::array<std::atomic<uint32_t>, timecycle_max_overrides> game_bits{};
    std::atomic<uint32_t> used{0u}; // slots that are not free (releasing ones too)
    std::atomic<uint64_t> frames{0u}; // frames an override was written in
    std::mutex mutex; // serializes the natives' changes to the slots
};

vise_status_t timecycle_var_set_native(void* user, NativeCallContext& ctx) noexcept;
vise_status_t timecycle_var_clear_native(void* user, NativeCallContext& ctx) noexcept;
vise_status_t timecycle_var_get_native(void* user, NativeCallContext& ctx) noexcept;

// Writes every override into the frame's array. Call it right after the
// game's timecycle update has applied its modifiers (the frame hook does), on
// the thread that ran it. Reads and writes only the array.
void apply_timecycle_overrides(TimecycleVarsNative& native) noexcept;

} // namespace vise::core
