#pragma once

// VISE::_SHOW_HINT: shows the game's own hint box (HUD message type 7, the
// box that explains something new, with a title and a body) with a mod's
// text. VISE builds the message the way the game's _PLAY_HUD_MESSAGE_07
// handler does, with literal text in place of a script's localized labels,
// and posts it while holding the lock that handler holds. The addresses come
// from the profile's hooks.hud_hint (see vise::core::HudHintHook).
//
// Lua: vise.native.call("VISE::_SHOW_HINT", "buf,buf,f32,u32,u32,u32,u32->i32",
//          title, body, seconds, f34, f38, f3c, f40)
//   title, body  buffers holding NUL-terminated UTF-8 text (title may be "");
//   seconds      how long the box stays up, 0 to 60 (the message's float at
//                +0x4C, which the game counts down). 0 keeps it up until it is
//                cleared: VISE then writes hud_hint_until_cleared_seconds;
//   f34..f40     written to the message's header ints at +0x34, +0x38, +0x3C
//                and +0x40 (scripts fill these from their own data; 0 is what
//                a script that leaves them out gets).
// Returns the game's message id, or 0 when the game turned the message down.
// The id can be passed to HUD::_CLEAR_MESSAGE_REQUEST(7, id).

#include <vise.h>
#include <vise/fault_guard.hpp>
#include <vise/game_call.hpp>
#include <vise/native_registry.hpp>
#include <vise/profile.hpp>

#include <atomic>
#include <cstddef>
#include <cstdint>
#include <string>

namespace vise::core {

inline constexpr uint64_t hud_hint_native_hash = 0x56495345484E5431ull; // "VISEHNT1"
inline constexpr const char* hud_hint_native_name = "VISE::_SHOW_HINT";
inline constexpr uint32_t hud_hint_native_args = 7u;

inline constexpr uint32_t hud_hint_message_type = 7u;
inline constexpr uint64_t hud_hint_message_size = 0xF8u;
inline constexpr std::size_t hud_hint_max_text = 255u; // bytes, without the NUL
inline constexpr float hud_hint_max_seconds = 60.0f;
// Written for seconds 0. The game drops a message whose time is 0 before it
// shows it; for a message its own code takes down it sets 5000 seconds
// (1.0.2.1, 0x0225CC3F).
inline constexpr float hud_hint_until_cleared_seconds = 5000.0f;

// The game functions and data VISE::_SHOW_HINT uses, at their addresses in
// the running game (or fakes, in tests).
struct HudHintGame {
    void* native_lock = nullptr;
    void (VISE_GAME_CALL *lock)(void* lock) = nullptr;
    void (VISE_GAME_CALL *unlock)(void* lock) = nullptr;
    void* (VISE_GAME_CALL *message_manager)() = nullptr;
    void* (VISE_GAME_CALL *allocate)(uint64_t size) = nullptr;
    void* (VISE_GAME_CALL *base_init)(void* message, uint32_t type, void* source_ref, void* source) = nullptr;
    void* (VISE_GAME_CALL *part_init)(void* part) = nullptr;
    void (VISE_GAME_CALL *set_string)(void* field, const char* text) = nullptr;
    uint32_t (VISE_GAME_CALL *post)(void* manager, uint32_t type, void* message) = nullptr;
    const void* vtable = nullptr;
    const void* vtable2 = nullptr;
};

// Fills `out` from a successful locate_code() run of hooks.hud_hint.locate:
// each address field from the step of the same name. Its code_checks stay
// empty (the patterns did that job). False when a field has no step.
bool hud_hint_from_located(const LocatorResult& located, HudHintHook& out);

// Fills `out` with the hook's addresses relative to `image_base`. False when
// any of them lies outside the image.
bool resolve_hud_hint(const HudHintHook& hook, uint64_t image_base, uint32_t image_size,
                      HudHintGame& out) noexcept;

// One hint.
struct HudHint {
    std::string title; // may be empty: no title line
    std::string body;
    float seconds = 0.0f;
    uint32_t field_34 = 0u;
    uint32_t field_38 = 0u;
    uint32_t field_3c = 0u;
    uint32_t field_40 = 0u;
};

// Builds the message and posts it. Returns the game's message id, or 0 when
// the game has no message manager yet or turned the message down (the game
// then deletes it). The caller must hold game.native_lock.
uint32_t build_and_post_hud_hint(const HudHintGame& game, const HudHint& hint);

// What the native needs at run time; `user` of hud_hint_native.
struct HudHintNative {
    HudHintGame game{};
    // True on a thread where the game's functions may be called (the game
    // script thread). Required.
    bool (*thread_ready)() noexcept = nullptr;
    // Told about a fault in one step ("lock", "build", "unlock"). Optional.
    void (*on_fault)(const char* step, const void* target, const FaultReport& report) noexcept =
        nullptr;
    // Set after any fault: the native then refuses every call.
    std::atomic<bool> disabled{false};
};

vise_status_t hud_hint_native(void* user, NativeCallContext& ctx) noexcept;

} // namespace vise::core
