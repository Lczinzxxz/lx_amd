#pragma once

/*
 * Shared input decisions for the ViceHook 0.12 pad/mouse surface.
 * Included from vicehook_v010.h after VH_PAD_* and VH_BLOCK_MOUSE.
 */

#ifdef __cplusplus

namespace vise::compat {

/* ViceHook pollPads: an XInput pad claims Xbox when it is used, or when nothing
   has been seen yet. An SDL pad claims PlayStation for types 4..6 (PS3/PS4/PS5)
   and Other otherwise, on the same rule. Idle pads do not replace a kind already chosen. */
inline int vh_pad_kind_observe(int current, bool xinput_connected, bool xinput_active,
                               bool sdl_connected, bool sdl_active, int sdl_type) noexcept
{
    int kind = current;
    if (xinput_connected && (xinput_active || kind == 0))
        kind = VH_PAD_XBOX;
    if (sdl_connected && (sdl_active || kind == 0))
        kind = (sdl_type >= 4 && sdl_type <= 6) ? VH_PAD_PLAYSTATION : VH_PAD_OTHER;
    return kind;
}

inline void vh_mouse_set_button(uint32_t& buttons, uint32_t bit, bool down) noexcept
{
    if (bit == 0u)
        return;
    if (down)
        buttons |= bit;
    else
        buttons &= ~bit;
}

inline void vh_mouse_add_wheel(int32_t& wheel, int32_t delta) noexcept
{
    wheel += delta;
}

inline void vh_mouse_note_game_saw(uint32_t& saw, uint32_t bit, bool down) noexcept
{
    if (bit == 0u)
        return;
    if (down)
        saw |= bit;
    else
        saw &= ~bit;
}

/* Who is asking. The runner's polls are hidden while a block is live. A plugin's
   own GetAsyncKeyState / GetKeyState / GetKeyboardState, and VISE Menu's, are not. */
enum class VhKeyCaller : unsigned {
    Game = 0,
    Plugin = 1,
    ViseMenu = 2,
};

/* Native ViceHook drops a block that ticks have stopped refreshing, so a pause
   or a load cannot leave the keyboard stuck. Callers still re-arm every frame. */
inline constexpr uint64_t kVhKeyboardBlockExpiryMs = 500;

inline bool vh_keyboard_is_key(int vk) noexcept
{
    return vk >= 0x08 && vk <= 0xFE;
}

inline bool vh_keyboard_block_fresh(uint64_t now_ms, uint64_t armed_ms,
                                    uint64_t expiry_ms = kVhKeyboardBlockExpiryMs) noexcept
{
    return armed_ms != 0u && now_ms >= armed_ms && (now_ms - armed_ms) < expiry_ms;
}

/* True when this query must look up. VH_BLOCK_KEYBOARD covers the keys runners
   poll (VODKA's GameInput scan is 0x08..0xFE, so Esc and V, not mouse buttons).
   blockGameKey covers that one vk. Plugin and menu callers are never hidden. */
inline bool vh_keyboard_hide_key(uint32_t block_flags, bool key_specifically_blocked,
                                 VhKeyCaller caller, int vk, uint64_t now_ms, uint64_t armed_ms,
                                 uint64_t expiry_ms = kVhKeyboardBlockExpiryMs) noexcept
{
    if (caller != VhKeyCaller::Game || vk <= 0 || vk > 0xFE)
        return false;
    const bool all_keys = (block_flags & VH_BLOCK_KEYBOARD) != 0u && vh_keyboard_is_key(vk);
    if (!all_keys && !key_specifically_blocked)
        return false;
    return vh_keyboard_block_fresh(now_ms, armed_ms, expiry_ms);
}

/* GetAsyncKeyState / GetKeyState: a hidden key is up, toggle bit included. */
inline int vh_keyboard_filter_async(int real, bool hide) noexcept
{
    return hide ? 0 : real;
}

/* GetKeyboardState keeps Caps/Num/Scroll (bit 0) and clears the down bit. */
inline unsigned char vh_keyboard_clear_down_bit(unsigned char state, bool hide) noexcept
{
    return hide ? static_cast<unsigned char>(state & 0x7Fu) : state;
}

/* Raw keyboard packet only. Mouse and HID packets stay. */
inline bool vh_keyboard_force_raw_up(bool keyboard_packet, bool hide) noexcept
{
    return keyboard_packet && hide;
}

inline unsigned vh_keyboard_raw_flags(unsigned flags, bool force_up) noexcept
{
    return force_up ? (flags | 1u) : flags;
}

inline unsigned vh_keyboard_raw_message(unsigned message, bool force_up) noexcept
{
    if (!force_up)
        return message;
    if (message == 0x100u)
        return 0x101u;
    if (message == 0x104u)
        return 0x105u;
    return message;
}

/* GetRawInputBuffer aligns each following RAWINPUT block to a pointer boundary,
   including when a variable-size HID packet precedes a keyboard packet. */
inline uint32_t vh_keyboard_raw_stride(uint32_t bytes) noexcept
{
    constexpr uint32_t alignment = static_cast<uint32_t>(sizeof(uintptr_t));
    return (bytes + alignment - 1u) & ~(alignment - 1u);
}

/* Clicks and wheel over the game window are eaten while VH_BLOCK_MOUSE is set.
   A release whose press the game already saw still goes through. */
inline bool vh_mouse_eat(uint32_t block_flags, bool over_game, uint32_t bit, bool down,
                         uint32_t game_saw) noexcept
{
    if ((block_flags & VH_BLOCK_MOUSE) == 0u || !over_game)
        return false;
    if (bit != 0u && !down && (game_saw & bit) != 0u)
        return false;
    return true;
}

#ifdef _WIN32 /* PengVIn port: user32 polling; the port reads the host's mouse instead. */
inline uint32_t vh_mouse_buttons_from_async() noexcept
{
    uint32_t bits = 0u;
    const auto down = [](int vk) noexcept {
        return (static_cast<unsigned short>(GetAsyncKeyState(vk)) & 0x8000u) != 0u;
    };
    if (down(VK_LBUTTON))
        bits |= 1u;
    if (down(VK_RBUTTON))
        bits |= 2u;
    if (down(VK_MBUTTON))
        bits |= 4u;
    return bits;
}
#endif

} // namespace vise::compat

#endif /* __cplusplus */
