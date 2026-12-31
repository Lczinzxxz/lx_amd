// Upstream's phone comms, custom social feed and phone page-turn wiring (core_dll.cpp, VISE 0.9.7)
// on PengVIn: the phone_comms_* hooks, register_phone_comms, the social feed's natives and bridge,
// the view focus pick detour, and the page keys game_ui.cpp reads from the host on Linux
// (pengvin_vise_phone_*). Defined in phone_social_platform.cpp.
#pragma once

#include <pengvin_mod.h>
#include <vise.h>
#include <vise/game_ui.hpp>
#include <vise/game_ui_runtime.hpp>

#include <cstdint>

namespace vise::core {
class NativeRegistry;
struct TextLabelsNative;
} // namespace vise::core

namespace vise::port {

// What core_dll.cpp's worker has in scope when it wires these up.
struct PhoneSocialSetup {
    vise::core::NativeRegistry* registry = nullptr;
    // Null when its native was not offered (upstream's text_labels_state.game.find_entry left unset).
    vise::core::TextLabelsNative* labels = nullptr;
    vise::core::GameUiRuntime* game_ui = nullptr;
    // make_game_ui_api's table for game_ui (the real one, not a plugin-facing wrapper).
    const vise_gameui_api_v1* ui = nullptr;
    uint64_t image_base = 0u;
    uint32_t image_size = 0u;
    // The image is build 1.0.2.1 (upstream's matched_profile->build == "1.0.2.1").
    bool image_matched = false;
    void (*log)(vise_log_level_t level, const char* line) noexcept = nullptr;
};

// After the game UI hooks, the label natives and the save blob are in: registers the
// phone comms and social natives, binds the comms hooks and installs the focus pick detour.
void phone_social_init(const PhoneSocialSetup& setup) noexcept;
// Before game_ui_shutdown: takes the focus pick detour out (its original stays callable).
void phone_social_stop_ui() noexcept;
// After game_ui_shutdown, while the runtime and labels still exist: the comms natives go
// and the comms state ends its call screen and withdraws its labels, as upstream's destructor.
// Safe to call more than once.
void phone_social_shutdown_comms() noexcept;
// Before the save blob service stops: the social natives go and the feed stores what persists.
// Also does phone_social_shutdown_comms when that has not run.
void phone_social_shutdown() noexcept;

// ---- Pieces that need no game, for tests ----

// The live state the phone comms hooks act on (upstream's PhoneCommsLive).
struct PhoneCommsLive {
    vise::core::TextLabelsNative* labels = nullptr;
    const vise_gameui_api_v1* ui = nullptr;
    vise::core::GameUiRuntime* game_ui = nullptr;
};

// The hooks that go through the game UI api, as core_dll.cpp's: a call screen the surface turns
// down (VISE_ERR_UNAVAILABLE) still counts as shown, updated or ended.
inline uint32_t phone_comms_post_feed(void* user, uint32_t, const char* title, const char* body, uint32_t,
                                      uint64_t, uint32_t)
{
    auto* const live = static_cast<PhoneCommsLive*>(user);
    if (!live || !live->ui || !live->ui->phone_feed_post || !title || !body)
        return 0u;
    uint32_t id = 0u;
    const vise_status_t status = live->ui->phone_feed_post(live->ui->ctx, title, body, 0u, &id);
    if (status != VISE_OK || id == 0u)
        return 0u;
    return id;
}

// The screen card a phone notification becomes when the phone's own notifications are not there.
inline vise_status_t phone_comms_notice_card(const PhoneCommsLive& live, const char* title, const char* body,
                                             uint64_t picture, uint32_t duration_ms, uint32_t& id)
{
    if (!live.ui || !live.ui->notice_show)
        return VISE_ERR_NOT_FOUND;
    const float seconds = duration_ms ? static_cast<float>(duration_ms) / 1000.0f : 4.0f;
    return live.ui->notice_show(live.ui->ctx, VISE_GAMEUI_NOTICE_CARD, title, body, picture, seconds, nullptr,
                                0u, &id);
}

inline uint32_t phone_comms_call_show(void* user, const char* caller, const char* status, uint64_t icon_key)
{
    auto* const live = static_cast<PhoneCommsLive*>(user);
    if (!live || !live->ui || !live->ui->phone_call_show || !caller)
        return 0u;
    uint32_t id = 0u;
    const vise_status_t result = live->ui->phone_call_show(
        live->ui->ctx, caller, status, icon_key, 0u, VISE_GAMEUI_PHONE_CALL_RINGING, &id);
    if (result != VISE_OK && result != VISE_ERR_UNAVAILABLE)
        return 0u;
    return id;
}

inline bool phone_comms_call_update(void* user, uint32_t screen_id, const char* caller, const char* status,
                                    int32_t state)
{
    auto* const live = static_cast<PhoneCommsLive*>(user);
    if (!live || !live->ui || !live->ui->phone_call_update || screen_id == 0u)
        return false;
    const vise_status_t result =
        live->ui->phone_call_update(live->ui->ctx, screen_id, caller, status, 0u, 0u, state);
    return result == VISE_OK || result == VISE_ERR_UNAVAILABLE;
}

inline bool phone_comms_call_end(void* user, uint32_t screen_id)
{
    auto* const live = static_cast<PhoneCommsLive*>(user);
    if (!live || !live->ui || !live->ui->phone_call_end || screen_id == 0u)
        return false;
    const vise_status_t status = live->ui->phone_call_end(live->ui->ctx, screen_id);
    return status == VISE_OK || status == VISE_ERR_UNAVAILABLE;
}

inline constexpr uint32_t phone_host_pad_slots = 4u; // XInput's four, PengVIn's pad slots

// XInput's thumb value for a host stick axis (-1..1, up positive on both).
inline int16_t phone_host_stick(float value) noexcept
{
    if (!(value == value)) // NaN
        return 0;
    const float clamped = value < -1.0f ? -1.0f : (value > 1.0f ? 1.0f : value);
    return static_cast<int16_t>(clamped * 32767.0f);
}

inline bool phone_host_pad_read(const pengvin_host_api_t* host, uint32_t slot,
                                vise::core::GameUiPhonePad& out) noexcept
{
    pengvin_pad_t raw{};
    if (!host->input.pad_state(slot, &raw))
        return false;
    uint16_t buttons = 0u;
    if ((raw.buttons & PENGVIN_PAD_DPAD_UP) != 0u)
        buttons |= 0x0001u; // XINPUT_GAMEPAD_DPAD_UP
    if ((raw.buttons & PENGVIN_PAD_DPAD_DOWN) != 0u)
        buttons |= 0x0002u; // XINPUT_GAMEPAD_DPAD_DOWN
    out = vise::core::GameUiPhonePad{buttons, phone_host_stick(raw.left_x), phone_host_stick(raw.left_y)};
    return true;
}

// The pad game_ui.cpp turns pages with, as upstream's phone_xinput_pad reads XInput: the pad read
// last while it still answers, else the first slot that does. `slot` is that pad
// (phone_host_pad_slots: none). False when no pad answers.
inline bool phone_host_pad(const pengvin_host_api_t* host, uint32_t& slot,
                           vise::core::GameUiPhonePad& out) noexcept
{
    if (!host || !host->input.pad_state) {
        slot = phone_host_pad_slots;
        return false;
    }
    if (slot < phone_host_pad_slots && phone_host_pad_read(host, slot, out))
        return true;
    slot = phone_host_pad_slots;
    for (uint32_t next = 0u; next < phone_host_pad_slots; ++next) {
        if (phone_host_pad_read(host, next, out)) {
            slot = next;
            return true;
        }
    }
    return false;
}

// GetAsyncKeyState's high bit for a virtual key, from the host.
inline bool phone_host_key_down(const pengvin_host_api_t* host, int virtual_key) noexcept
{
    return host && host->input.is_key_down && virtual_key >= 0 && virtual_key <= 255 &&
           host->input.is_key_down(static_cast<uint8_t>(virtual_key));
}

// Whether the game's window is in front. Upstream reads the keys anyway when it cannot ask
// (no GetForegroundWindow): so here when the host has no window_focused.
inline bool phone_host_window_in_front(const pengvin_host_api_t* host) noexcept
{
    return !host || !host->input.window_focused || host->input.window_focused();
}

} // namespace vise::port
