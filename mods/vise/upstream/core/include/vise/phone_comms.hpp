#pragma once

// Transient phone notifications, two-way SMS threads, and an incoming-call
// state machine. Nothing in this subsystem writes the game's saved message
// slots. VISE::_ADD_TEXT_MESSAGE persists a slot (state 0x00102010) into the
// next save and has no remove, so the stock writer is not called unless the
// host installs both add_stock_message and undo_stock_message. Thread clear
// and shutdown run the undo, then drop the in-memory copy.
//
// Live delivery, when the host has bound the hooks, uses only reversible or
// non-saving surfaces:
//   - HUD hint message type 7 (VISE::_SHOW_HINT / hooks.hud_hint)
//   - a text-label override (VISE::_SET_TEXT_LABEL), withdrawn on clear
//   - UiCallScreen field overrides (phone_call_show / update / end), which
//     save and restore the script's own fields
// A missing hook, a fault, or a game that turns the surface down leaves the
// in-memory record in place and the save tables unchanged.
//
// Lua:
//   vise.native.call("VISE::_PHONE_NOTIFY", "u32,buf,buf,buf,u32->u32",
//                    contact, sender, title, body, flags)
//   vise.native.call("VISE::_SMS_SEND", "u32,buf,i32,u32->u32",
//                    contact, body, direction, stock_hash)
//   vise.native.call("VISE::_SMS_SET_REPLIES", "u32,buf->i32", contact, replies)
//   vise.native.call("VISE::_SMS_POLL_REPLY", "u32,i32->i32,u32", contact, choice)
//   vise.native.call("VISE::_SMS_CLEAR_THREAD", "u32->b", contact)
//   vise.native.call("VISE::_PHONE_INCOMING_CALL", "u32,buf,buf,u32->u32",
//                    contact, caller, status, flags)
//   vise.native.call("VISE::_PHONE_CALL_STATE", "i32->u32,u32,u32", action)
//   vise.native.call("VISE::_PHONE_END_CALL", "u32->b", reason)
//
// SMS replies are one UTF-8 line per choice, separated by '\n' (1..8 lines,
// each 1..63 bytes). On SMS_POLL_REPLY, -2 consumes a Messenger open and
// clears unread on success, -3 polls a Messenger reply, and -1 consumes a
// queued reply. All report the pre-poll unread count. choice >= 0 selects
// that reply, appends it as an outgoing message, and leaves it queued.
// phone_comms_select_reply does the same select from C++ (the contact-choice
// path). direction is 0 incoming or 1 outgoing. stock_hash 0 skips the label
// publish and the reversible save mirror.
//
// Call phases are idle -> ringing -> active -> ended. Answer is action 1 on
// PHONE_CALL_STATE. Hangup (reason 0) is active only. Decline (reason 1) is
// ringing only. Dismiss (reason 2) moves ended back to idle, and from ringing
// or active it takes the matching end first and stops on ended.
// PHONE_CALL_STATE returns phase, call id, contact hash.

#include <vise.h>
#include <vise/fault_guard.hpp>
#include <vise/native_registry.hpp>

#include <cstddef>
#include <cstdint>
#include <memory>
#include <mutex>

namespace vise::core {

inline constexpr uint64_t phone_notify_native_hash = 0x5649534550484E31ull;       // "VISEPHN1"
inline constexpr uint64_t sms_send_native_hash = 0x56495345534D5331ull;           // "VISESMS1"
inline constexpr uint64_t sms_set_replies_native_hash = 0x56495345534D5332ull;    // "VISESMS2"
inline constexpr uint64_t sms_poll_reply_native_hash = 0x56495345534D5333ull;     // "VISESMS3"
inline constexpr uint64_t sms_clear_thread_native_hash = 0x56495345534D5330ull;   // "VISESMS0"
inline constexpr uint64_t phone_incoming_call_native_hash = 0x5649534550484331ull; // "VISEPHC1"
inline constexpr uint64_t phone_call_state_native_hash = 0x5649534550484332ull;   // "VISEPHC2"
inline constexpr uint64_t phone_end_call_native_hash = 0x5649534550484330ull;     // "VISEPHC0"

inline constexpr const char* phone_notify_native_name = "VISE::_PHONE_NOTIFY";
inline constexpr const char* sms_send_native_name = "VISE::_SMS_SEND";
inline constexpr const char* sms_set_replies_native_name = "VISE::_SMS_SET_REPLIES";
inline constexpr const char* sms_poll_reply_native_name = "VISE::_SMS_POLL_REPLY";
inline constexpr const char* sms_clear_thread_native_name = "VISE::_SMS_CLEAR_THREAD";
inline constexpr const char* phone_incoming_call_native_name = "VISE::_PHONE_INCOMING_CALL";
inline constexpr const char* phone_call_state_native_name = "VISE::_PHONE_CALL_STATE";
inline constexpr const char* phone_end_call_native_name = "VISE::_PHONE_END_CALL";

// The timed form appends u64 picture and u32 duration in milliseconds.
// Without label/silent flags it returns the display ID and retains no notice.
inline constexpr uint32_t phone_notify_native_args = 5u;
inline constexpr uint32_t sms_send_native_args = 4u;
inline constexpr uint32_t sms_set_replies_native_args = 2u;
inline constexpr uint32_t sms_poll_reply_native_args = 2u;
inline constexpr uint32_t sms_clear_thread_native_args = 1u;
inline constexpr uint32_t phone_incoming_call_native_args = 4u;
inline constexpr uint32_t phone_call_state_native_args = 1u;
inline constexpr uint32_t phone_end_call_native_args = 1u;

inline constexpr uint32_t phone_call_idle = 0u;
inline constexpr uint32_t phone_call_ringing = 1u;
inline constexpr uint32_t phone_call_active = 2u;
inline constexpr uint32_t phone_call_ended = 3u;

inline constexpr int32_t phone_call_poll = 0;
inline constexpr int32_t phone_call_answer = 1;

inline constexpr uint32_t phone_end_hangup = 0u;
inline constexpr uint32_t phone_end_decline = 1u;
inline constexpr uint32_t phone_end_dismiss = 2u;

inline constexpr uint32_t phone_sms_incoming = 0u;
inline constexpr uint32_t phone_sms_outgoing = 1u;

// PHONE_NOTIFY flags. Any other bit is refused.
inline constexpr uint32_t phone_notify_sms = 0x1u;
inline constexpr uint32_t phone_notify_call = 0x2u;
inline constexpr uint32_t phone_notify_silent = 0x4u; // skip hint and feed hooks
inline constexpr uint32_t phone_notify_label = 0x8u;  // publish body on the contact hash
inline constexpr uint32_t phone_notify_flag_mask =
    phone_notify_sms | phone_notify_call | phone_notify_silent | phone_notify_label;

inline constexpr std::size_t phone_comms_max_notifications = 32u;
inline constexpr std::size_t phone_comms_max_threads = 32u;
inline constexpr std::size_t phone_comms_max_messages = 64u;
inline constexpr std::size_t phone_comms_max_replies = 8u;
inline constexpr std::size_t phone_comms_body_cap = 255u;
inline constexpr std::size_t phone_comms_title_cap = 255u;
inline constexpr std::size_t phone_comms_sender_cap = 63u;
inline constexpr std::size_t phone_comms_caller_cap = 63u;
inline constexpr std::size_t phone_comms_status_cap = 63u;
inline constexpr std::size_t phone_comms_reply_cap = 63u;
inline constexpr std::size_t phone_comms_reply_blob_cap =
    phone_comms_max_replies * (phone_comms_reply_cap + 1u) - 1u;

// Host hooks. Every pointer is optional. A null pair (add without undo, or
// undo without add) never calls the stock writer. Hooks must not re-enter
// phone_comms. A fault clears that hook until the host binds it again.
struct PhoneCommsHooks {
    uint32_t (*post_hint)(void* user, uint32_t contact, const char* title, const char* body, uint32_t style,
                          uint64_t picture, uint32_t duration_ms) = nullptr;
    uint32_t (*post_feed)(void* user, uint32_t contact, const char* title, const char* body, uint32_t style,
                          uint64_t picture, uint32_t duration_ms) = nullptr;
    bool (*set_label)(void* user, uint32_t hash, const char* text) = nullptr;
    bool (*clear_label)(void* user, uint32_t hash) = nullptr;
    bool (*add_stock_message)(void* user, uint32_t message_hash) = nullptr;
    bool (*undo_stock_message)(void* user, uint32_t message_hash) = nullptr;
    uint32_t (*call_show)(void* user, const char* caller, const char* status, uint64_t icon_key) =
        nullptr;
    bool (*call_update)(void* user, uint32_t screen_id, const char* caller, const char* status,
                        int32_t state) = nullptr;
    bool (*call_end)(void* user, uint32_t screen_id) = nullptr;
    bool (*messenger_upsert)(void* user, uint32_t contact, const char* body, bool unread) = nullptr;
    bool (*messenger_set_replies)(void* user, uint32_t contact, const char* const* replies,
                                  uint32_t count) = nullptr;
    bool (*messenger_remove)(void* user, uint32_t contact) = nullptr;
    bool (*messenger_poll_open)(void* user, uint32_t contact) = nullptr;
    int32_t (*messenger_poll_reply)(void* user, uint32_t contact) = nullptr;
    void* user = nullptr;
    void (*on_fault)(const char* step, const void* target, const FaultReport& report) noexcept =
        nullptr;
};

struct PhoneNoticeInfo {
    uint32_t id = 0u;
    uint32_t contact = 0u;
    uint32_t flags = 0u;
    uint32_t hint_id = 0u;
    uint32_t feed_id = 0u;
    uint32_t label_hash = 0u;
    char sender[phone_comms_sender_cap + 1u] = {};
    char title[phone_comms_title_cap + 1u] = {};
    char body[phone_comms_body_cap + 1u] = {};
};

struct PhoneSmsInfo {
    uint32_t id = 0u;
    uint32_t direction = 0u;
    uint32_t stock_hash = 0u;
    uint32_t label_hash = 0u;
    uint32_t stock_staged = 0u;
    char body[phone_comms_body_cap + 1u] = {};
};

struct PhoneCallInfo {
    uint32_t phase = phone_call_idle;
    uint32_t id = 0u;
    uint32_t contact = 0u;
    uint32_t screen_id = 0u;
    char caller[phone_comms_caller_cap + 1u] = {};
    char status[phone_comms_status_cap + 1u] = {};
};

struct PhoneCommsStore;

struct PhoneCommsNative {
    PhoneCommsNative() noexcept;
    ~PhoneCommsNative();
    PhoneCommsNative(const PhoneCommsNative&) = delete;
    PhoneCommsNative& operator=(const PhoneCommsNative&) = delete;

    PhoneCommsHooks hooks{};
    mutable std::mutex mutex;
    bool closed = false;
    std::unique_ptr<PhoneCommsStore> store;
};

vise_status_t register_phone_comms(NativeRegistry& registry, PhoneCommsNative& native) noexcept;
void phone_comms_set_hooks(PhoneCommsNative& native, const PhoneCommsHooks& hooks) noexcept;
void phone_comms_shutdown(PhoneCommsNative& native) noexcept;

vise_status_t phone_notify(PhoneCommsNative& native, uint32_t contact, const char* sender,
                           const char* title, const char* body, uint32_t flags,
                           uint32_t& out_id) noexcept;
vise_status_t phone_sms_send(PhoneCommsNative& native, uint32_t contact, const char* body,
                             int32_t direction, uint32_t stock_hash, uint32_t& out_id) noexcept;
vise_status_t phone_sms_set_replies(PhoneCommsNative& native, uint32_t contact, const char* replies,
                                    int32_t& out_count) noexcept;
vise_status_t phone_sms_poll_reply(PhoneCommsNative& native, uint32_t contact, int32_t choice,
                                   int32_t& out_reply, uint32_t& out_unread) noexcept;
vise_status_t phone_sms_clear(PhoneCommsNative& native, uint32_t contact, bool& out_ok) noexcept;
vise_status_t phone_incoming_call(PhoneCommsNative& native, uint32_t contact, const char* caller,
                                  const char* status, uint32_t flags, uint32_t& out_id) noexcept;
vise_status_t phone_call_state(PhoneCommsNative& native, int32_t action, uint32_t& out_phase,
                               uint32_t& out_id, uint32_t& out_contact) noexcept;
vise_status_t phone_end_call(PhoneCommsNative& native, uint32_t reason, bool& out_ok) noexcept;

uint32_t phone_comms_notification_count(PhoneCommsNative& native) noexcept;
bool phone_comms_notification_at(PhoneCommsNative& native, uint32_t index,
                                 PhoneNoticeInfo& out) noexcept;
uint32_t phone_comms_thread_count(PhoneCommsNative& native) noexcept;
uint32_t phone_comms_message_count(PhoneCommsNative& native, uint32_t contact) noexcept;
bool phone_comms_message_at(PhoneCommsNative& native, uint32_t contact, uint32_t index,
                            PhoneSmsInfo& out) noexcept;
uint32_t phone_comms_unread(PhoneCommsNative& native, uint32_t contact) noexcept;
uint32_t phone_comms_reply_count(PhoneCommsNative& native, uint32_t contact) noexcept;
bool phone_comms_reply_at(PhoneCommsNative& native, uint32_t contact, uint32_t index, char* out,
                          std::size_t out_cap) noexcept;
bool phone_comms_select_reply(PhoneCommsNative& native, uint32_t contact, uint32_t index) noexcept;
uint32_t phone_comms_staged_saves(PhoneCommsNative& native) noexcept;
bool phone_comms_call_info(PhoneCommsNative& native, PhoneCallInfo& out) noexcept;

vise_status_t phone_notify_native(void* user, NativeCallContext& ctx) noexcept;
vise_status_t sms_send_native(void* user, NativeCallContext& ctx) noexcept;
vise_status_t sms_set_replies_native(void* user, NativeCallContext& ctx) noexcept;
vise_status_t sms_poll_reply_native(void* user, NativeCallContext& ctx) noexcept;
vise_status_t sms_clear_thread_native(void* user, NativeCallContext& ctx) noexcept;
vise_status_t phone_incoming_call_native(void* user, NativeCallContext& ctx) noexcept;
vise_status_t phone_call_state_native(void* user, NativeCallContext& ctx) noexcept;
vise_status_t phone_end_call_native(void* user, NativeCallContext& ctx) noexcept;

} // namespace vise::core
