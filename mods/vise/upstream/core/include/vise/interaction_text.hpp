#pragma once

// VISE::_SET_INTERACTION_PROMPT_TEXT: gives one of the game's interactions
// (PLAYER::_REGISTER_STANDALONE_INTERACTION, or an option of
// _REGISTER_INTERACTION_GROUP) a prompt with a mod's own words, the way the
// game's PLAYER::_SET_PLAYER_ACTION_PROMPT_LABEL_TEXT does with a localized
// text. That native turns its text into a string and hands the string to a
// game function that copies it into a command queued on the interaction; VISE
// hands that function literal text instead, under the lock the native holds.
// The addresses come from the profile's hooks.interaction_text (see
// vise::core::InteractionTextHook).
//
// Lua: vise.native.call("VISE::_SET_INTERACTION_PROMPT_TEXT", "i32,buf->", id, text)
//   id    the interaction handle the register native (or
//         PLAYER::_ADD_INTERACTION_OPTION / _GET_PLAYER_GROUP_OPTION_BY_NAME)
//         returned. The game ignores an id that is not a live interaction.
//   text  a buffer holding NUL-terminated UTF-8 text, at most
//         interaction_text_max bytes, no control characters. "" leaves the
//         button alone in the prompt. Called after
//         PLAYER::_SET_PLAYER_ACTION_PROMPT_LABEL, the text replaces the
//         label's (seen in game 1.0.2.1).
// scripts/lib/prompt_helpers.luau wraps the whole recipe (make a prompt at a
// position or on an entity, set its words, read presses, remove it).

#include <vise.h>
#include <vise/fault_guard.hpp>
#include <vise/native_registry.hpp>
#include <vise/profile.hpp>

#include <atomic>
#include <cstddef>
#include <cstdint>

namespace vise::core {

inline constexpr uint64_t interaction_text_native_hash = 0x5649534549505431ull; // "VISEIPT1"
inline constexpr const char* interaction_text_native_name = "VISE::_SET_INTERACTION_PROMPT_TEXT";
inline constexpr uint32_t interaction_text_native_args = 2u;
inline constexpr std::size_t interaction_text_max = 255u; // bytes, without the NUL

#if !defined(_WIN32) && (defined(__x86_64__) || defined(__amd64__))
#    define VISE_ITEXT_GAME_CALL __attribute__((ms_abi))
#else
#    define VISE_ITEXT_GAME_CALL
#endif

// The game functions and data the native uses, at their addresses in the
// running game (or fakes, in tests).
struct InteractionTextGame {
    void* native_lock = nullptr;
    void (VISE_ITEXT_GAME_CALL *lock)(void* lock) = nullptr;
    void (VISE_ITEXT_GAME_CALL *unlock)(void* lock) = nullptr;
    // (interaction id, text): copies the text into a command queued on the
    // interaction; does nothing for an id that is not a live interaction.
    void (VISE_ITEXT_GAME_CALL *set_text)(int32_t id, const char* text) = nullptr;
};

// Fills `out` from a successful locate_code() run of
// hooks.interaction_text.locate: each address field from the step of the same
// name. False when a field has no step.
bool interaction_text_from_located(const LocatorResult& located, InteractionTextHook& out);

// Fills `out` with the hook's addresses relative to `image_base`. False when
// any of them is 0 or lies outside the image.
bool resolve_interaction_text(const InteractionTextHook& hook, uint64_t image_base,
                              uint32_t image_size, InteractionTextGame& out) noexcept;

// What the native needs at run time; `user` of interaction_text_native.
struct InteractionTextNative {
    InteractionTextGame game{};
    // True on a thread where the game's functions may be called (the game
    // script thread). Required.
    bool (*thread_ready)() noexcept = nullptr;
    // Told about a fault in one step ("lock", "set_text", "unlock"). Optional.
    void (*on_fault)(const char* step, const void* target, const FaultReport& report) noexcept =
        nullptr;
    // Set after any fault: the native then refuses every call.
    std::atomic<bool> disabled{false};
};

vise_status_t interaction_text_native(void* user, NativeCallContext& ctx) noexcept;

} // namespace vise::core
