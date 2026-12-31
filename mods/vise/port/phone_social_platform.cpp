// Upstream's phone comms, custom social feed and phone page-turn wiring (core_dll.cpp, VISE 0.9.7)
// on PengVIn. What core_dll.cpp's worker does with locals (phone_live, phone_comms_state,
// social_feed, phone_focus_pick_hook) lives here for the session; the hooks go in through the
// host's detours, and the page keys come from the host's keyboard, pads and window focus.

#include "phone_social_platform.hpp"

#include "call_site_hook.hpp"
#include "pengvin_host.hpp"

#include <vise/native_registry.hpp>
#include <vise/phone_comms.hpp>
#include <vise/social_feed.hpp>
#include <vise/text_labels.hpp>

#include <array>
#include <atomic>
#include <cstring>
#include <memory>
#include <string>

// In core_platform.cpp: the title's own code (port/title_code.hpp).
extern "C" bool pengvin_vise_title_code(const void* site, uint8_t* out, size_t len) noexcept;
extern "C" bool pengvin_vise_install_detour(void* site, const uint8_t* expected, size_t expected_len,
                                            void* detour, void** out_trampoline) noexcept;
extern "C" bool pengvin_vise_remove_detour(void* site) noexcept;
extern "C" const char* pengvin_vise_last_detour_refusal() noexcept;

namespace vise::port {
namespace {

static_assert(vise::core::phone_call_idle == VISE_GAMEUI_PHONE_CALL_IDLE);
static_assert(vise::core::phone_call_ringing == VISE_GAMEUI_PHONE_CALL_RINGING);
static_assert(vise::core::phone_call_active == VISE_GAMEUI_PHONE_CALL_CONNECTED);
static_assert(vise::core::phone_call_ended == VISE_GAMEUI_PHONE_CALL_ENDED);

// The host writes the original into game_ui_phone_focus_pick_original before the detour goes live,
// as upstream's InlineHook does through its std::atomic<void*>*.
static_assert(sizeof(std::atomic<void*>) == sizeof(void*) && std::atomic<void*>::is_always_lock_free);

// The view's focus pick and its check (core_dll.cpp): RVAs and bytes of 1.0.2.1.
constexpr uint32_t focus_pick_rva = 0x0232F000u;
constexpr uint32_t focus_reset_rva = 0x057CEFA7u;
constexpr uint32_t focus_reset_return_rva = 0x057CEFBBu;
constexpr uint32_t grid_panel_vtable_rva = 0x0631B7F0u;
constexpr std::array<uint8_t, 15> pick_prologue = {
    0x41, 0x56, 0x56, 0x57, 0x55, 0x53, 0x48, 0x83,
    0xEC, 0x40, 0x89, 0xCD, 0x4C, 0x89, 0xC1,
};
constexpr std::array<uint8_t, 49> reset_pick_and_focus = {
    0x88, 0x5C, 0x24, 0x28, 0xC7, 0x44, 0x24, 0x20, 0x00, 0x00,
    0x00, 0x00, 0x4D, 0x89, 0xE0, 0xE8, 0x45, 0x00, 0xB6, 0xFC,
    0x41, 0x8B, 0x44, 0x24, 0x0C, 0x45, 0x8B, 0x4C, 0x24, 0x08,
    0x4D, 0x8B, 0x04, 0x24, 0x4C, 0x89, 0xF9, 0x4C, 0x89, 0xF2,
    0x89, 0x44, 0x24, 0x20, 0xE8, 0x08, 0xC7, 0xB3, 0xFC,
};

struct PhoneSocialState {
    vise::core::NativeRegistry* registry = nullptr;
    PhoneCommsLive live{};
    std::unique_ptr<vise::core::PhoneCommsNative> comms;
    bool comms_registered = false;
    bool sound_registered = false;
    std::unique_ptr<vise::core::SocialFeed> social;
    bool social_registered = false;
    void* focus_pick_site = nullptr;
    void (*log)(vise_log_level_t, const char*) noexcept = nullptr;
};

PhoneSocialState g_state;

// The game thread's pad (upstream's g_phone_xinput.slot).
uint32_t g_phone_pad_slot = phone_host_pad_slots;

void log_line(vise_log_level_t level, const std::string& line) noexcept
{
    if (g_state.log)
        g_state.log(level, line.c_str());
}

// What init_game_ui returned (game_ui_ready in core_dll.cpp), from the flags it returned it from.
bool game_ui_initialized(const vise::core::GameUiRuntime& runtime) noexcept
{
    return runtime.hud_ready || runtime.prompt_ready || runtime.prompt_stack_ready.load() ||
           runtime.picture_ready.load(std::memory_order_acquire) || runtime.page_symbols_ok ||
           runtime.radio_symbols_ok || runtime.pause_symbols_ok || runtime.settings_symbols_ok ||
           runtime.phone_symbols_ok || runtime.map_symbols_ok || runtime.map_sprites_symbols_ok;
}

// ---- core_dll.cpp's phone_comms_* hooks that need core state (the api ones are in the header) ----

// The phone's own notification (bottom right), or a screen card where the phone has none.
uint32_t phone_comms_post_hint(void* user, uint32_t contact, const char* title, const char* body, uint32_t style,
                               uint64_t picture, uint32_t duration_ms)
{
    auto* const live = static_cast<PhoneCommsLive*>(user);
    if (!live || !live->game_ui || !body)
        return 0u;
    const char* const safe_title = title ? title : "";
    if (safe_title[0] == '\0' && body[0] == '\0')
        return 0u;
    uint32_t id = 0u;
    const auto kind = (style & vise::core::phone_notify_call) != 0u
                          ? vise::core::PhoneNotificationKind::call
                          : ((style & vise::core::phone_notify_sms) != 0u ? vise::core::PhoneNotificationKind::sms
                                                                          : vise::core::PhoneNotificationKind::app);
    auto status =
        vise::core::game_ui_phone_notify(*live->game_ui, safe_title, body, picture, duration_ms, kind, id, contact);
    if (status == VISE_ERR_NOT_FOUND)
        status = phone_comms_notice_card(*live, safe_title, body, picture, duration_ms, id);
    if (status != VISE_OK || id == 0u)
        return 0u;
    if ((style & vise::core::phone_notify_sms) != 0u)
        (void)vise::core::game_ui_phone_sound(*live->game_ui, vise::core::phone_notification_sound);
    return id;
}

// The header's call screen, ringing.
uint32_t phone_comms_call_ring(void* user, const char* caller, const char* status, uint64_t icon_key)
{
    const uint32_t id = phone_comms_call_show(user, caller, status, icon_key);
    if (id != 0u) {
        if (auto* const runtime = static_cast<PhoneCommsLive*>(user)->game_ui)
            (void)vise::core::game_ui_phone_sound(*runtime, vise::core::phone_ring_sound);
    }
    return id;
}

bool phone_comms_set_label(void* user, uint32_t hash, const char* text)
{
    auto* const live = static_cast<PhoneCommsLive*>(user);
    if (!live || !live->labels || hash == 0u || !text)
        return false;
    vise::core::NativeCallContext ctx;
    if (!ctx.push_u64(hash) || !ctx.push_ptr(text))
        return false;
    if (vise::core::text_label_set_native(live->labels, ctx) != VISE_OK)
        return false;
    return ctx.return_u64() == 1u;
}

bool phone_comms_clear_label(void* user, uint32_t hash)
{
    auto* const live = static_cast<PhoneCommsLive*>(user);
    if (!live || !live->labels || hash == 0u)
        return false;
    vise::core::NativeCallContext ctx;
    if (!ctx.push_u64(hash))
        return false;
    if (vise::core::text_label_clear_native(live->labels, ctx) != VISE_OK)
        return false;
    return ctx.return_u64() == 1u;
}

bool phone_comms_messenger_upsert(void* user, uint32_t contact, const char* body, bool unread)
{
    auto* const live = static_cast<PhoneCommsLive*>(user);
    if (!live || !live->game_ui || contact == 0u || !body)
        return false;
    return vise::core::game_ui_phone_messenger_upsert(*live->game_ui, contact, nullptr, body, unread, 0u,
                                                      !unread) == VISE_OK;
}

bool phone_comms_messenger_set_replies(void* user, uint32_t contact, const char* const* replies, uint32_t count)
{
    auto* const live = static_cast<PhoneCommsLive*>(user);
    if (!live || !live->game_ui || contact == 0u)
        return false;
    return vise::core::game_ui_phone_messenger_set_replies(*live->game_ui, contact, replies, count) == VISE_OK;
}

bool phone_comms_messenger_remove(void* user, uint32_t contact)
{
    auto* const live = static_cast<PhoneCommsLive*>(user);
    if (!live || !live->game_ui || contact == 0u)
        return false;
    return vise::core::game_ui_phone_messenger_remove(*live->game_ui, contact) == VISE_OK;
}

bool phone_comms_messenger_poll_open(void* user, uint32_t contact)
{
    auto* const live = static_cast<PhoneCommsLive*>(user);
    if (!live || !live->game_ui || contact == 0u)
        return false;
    return vise::core::game_ui_phone_messenger_poll_open(*live->game_ui, contact);
}

int32_t phone_comms_messenger_poll_reply(void* user, uint32_t contact)
{
    auto* const live = static_cast<PhoneCommsLive*>(user);
    if (!live || !live->game_ui || contact == 0u)
        return -1;
    return vise::core::game_ui_phone_messenger_poll_reply(*live->game_ui, contact);
}

constexpr uint64_t phone_play_sound_native_hash = 0x5649534550485331ull; // "VISEPHS1"

// core_dll.cpp: right after the registry. The in-memory natives go in even with no hook bound.
void register_comms(vise::core::NativeRegistry& registry, vise::core::GameUiRuntime* game_ui) noexcept
{
    if (game_ui)
        g_state.sound_registered =
            registry.register_native(phone_play_sound_native_hash, &vise::core::phone_sound_native, game_ui,
                                     "VISE::_PHONE_PLAY_SOUND") == VISE_OK;
    g_state.comms = std::make_unique<vise::core::PhoneCommsNative>();
    if (vise::core::register_phone_comms(registry, *g_state.comms) == VISE_OK) {
        g_state.comms_registered = true;
        log_line(VISE_LOG_INFO, "phone comms: notifications, sms, and calls registered");
    } else {
        log_line(VISE_LOG_WARN, "phone comms: registration failed");
    }
}

// core_dll.cpp: after the game UI hooks (phone_live and phone_hooks).
void bind_comms_hooks(const PhoneSocialSetup& setup) noexcept
{
    auto& live = g_state.live;
    live.labels = setup.labels;
    live.game_ui = setup.game_ui;
    live.ui = setup.game_ui && setup.ui && game_ui_initialized(*setup.game_ui) ? setup.ui : nullptr;
    vise::core::PhoneCommsHooks hooks{};
    hooks.user = &live;
    if (live.ui && live.ui->notice_show)
        hooks.post_hint = &phone_comms_post_hint;
    if (live.labels && live.labels->game.find_entry) {
        hooks.set_label = &phone_comms_set_label;
        hooks.clear_label = &phone_comms_clear_label;
    }
    if (live.ui) {
        hooks.post_feed = &phone_comms_post_feed;
        hooks.call_show = &phone_comms_call_ring;
        hooks.call_update = &phone_comms_call_update;
        hooks.call_end = &phone_comms_call_end;
        hooks.messenger_upsert = &phone_comms_messenger_upsert;
        hooks.messenger_set_replies = &phone_comms_messenger_set_replies;
        hooks.messenger_remove = &phone_comms_messenger_remove;
        hooks.messenger_poll_open = &phone_comms_messenger_poll_open;
        hooks.messenger_poll_reply = &phone_comms_messenger_poll_reply;
    }
    vise::core::phone_comms_set_hooks(*g_state.comms, hooks);
}

// core_dll.cpp: the custom feed. Catalog bytes are checked on 1.0.2.1; the phone feed itself stays
// a script heap and is never written. It persists through save_blob (save_blob_platform.cpp).
void register_social(const PhoneSocialSetup& setup, vise::core::NativeRegistry& registry) noexcept
{
    try {
        g_state.social = std::make_unique<vise::core::SocialFeed>();
    } catch (...) {
        log_line(VISE_LOG_WARN, "VISE::_SOCIAL_* not offered: registration failed");
        return;
    }
    auto& feed = *g_state.social;
    // Persistence loads lazily on the first keyed post (upstream 7dd9bbe) so clean boots do not
    // register a save_blob entry when no social-feed mod is active.
    if (setup.image_matched)
        (void)feed.bind_game_image(static_cast<uintptr_t>(setup.image_base), setup.image_size);
    feed.attach_bridge();
    if (registry.contains(vise::core::social_register_profile_hash)) {
        log_line(VISE_LOG_WARN, "VISE::_SOCIAL_* not offered: hash already registered");
    } else if (vise::core::register_social_natives(registry, feed) != VISE_OK) {
        log_line(VISE_LOG_WARN, "VISE::_SOCIAL_* not offered: registration failed");
    } else {
        g_state.social_registered = true;
        log_line(VISE_LOG_INFO, std::string("VISE::_SOCIAL_* ready (catalog ") +
                                    (feed.catalog_matched() ? "matched" : "unmatched") +
                                    ", feed writer unverified)");
    }
}

// core_dll.cpp: page turns keep the column. After the grid's refill the view's focus reset asks the
// grid's panel for its first tile through the focus pick (0x14232F000, called at 0x1457CEFB6 with
// its result at rsp+0x38, which the focus call at 0x1457CEFD3 takes); the detour turns that pick to
// the tile in the turn's column, on the phone grid's panel class (vtable 0x14631B7F0) only. The
// detour tells the reset's call by its return address: the host's detour entry is a jump, so the
// title's return address is the detour's own.
void install_focus_pick(const PhoneSocialSetup& setup) noexcept
{
    if (!setup.game_ui || !setup.game_ui->phone_ready.load(std::memory_order_acquire))
        return;
    const auto at = [&setup](uint32_t rva) {
        return reinterpret_cast<void*>(static_cast<uintptr_t>(setup.image_base + rva));
    };
    std::string hook_error = "the view's focus reset differs";
    bool focus_pick_ok = false;
    std::array<uint8_t, reset_pick_and_focus.size()> reset_now{};
    if (pengvin_vise_title_code(at(focus_reset_rva), reset_now.data(), reset_now.size()) &&
        reset_now == reset_pick_and_focus) {
        hook_error.clear();
        vise::core::game_ui_phone_focus_pick_install(at(focus_reset_return_rva), at(grid_panel_vtable_rva));
        focus_pick_ok = pengvin_vise_install_detour(
            at(focus_pick_rva), pick_prologue.data(), pick_prologue.size(),
            reinterpret_cast<void*>(&vise::core::game_ui_phone_focus_pick),
            reinterpret_cast<void**>(&vise::core::game_ui_phone_focus_pick_original()));
        if (focus_pick_ok) {
            g_state.focus_pick_site = at(focus_pick_rva);
        } else {
            const char* why = pengvin_vise_last_detour_refusal();
            hook_error = why ? why : "PengVIn refused the hook";
        }
    }
    if (focus_pick_ok)
        log_line(VISE_LOG_INFO, "game ui phone: page turns keep the column (focus pick hook installed)");
    else
        log_line(VISE_LOG_WARN, "game ui phone: page turns land on the first tile (focus pick hook not "
                                "installed: " + hook_error + ")");
}

void install_phone_flow(const PhoneSocialSetup& setup) noexcept
{
    if (!setup.game_ui || !setup.game_ui->phone_contacts_ready.load(std::memory_order_acquire) ||
        !setup.game_ui->phone_flow_symbols_ok)
        return;
    const pengvin_host_api_t* const host = pengvin_vise_host();
    if (!host) {
        log_line(VISE_LOG_WARN, "game ui: phone flow hook not installed: host API unavailable");
        return;
    }
    // phone_flow_start_rva (0x0402F120) has a rel32 call at byte +12 which PengVIn's 14-byte detour
    // relocator refuses. Check and prepare the two verified 5-byte call/tail-jump sites (phone.flow.app
    // and phone.flow.child) as a group before staging either one.
    constexpr uint32_t phone_flow_app_call_rva = 0x01DBC156u;   // E8 C5 2F 27 02 -> 0x0402F120
    constexpr uint32_t phone_flow_child_jmp_rva = 0x0402EF99u;  // E9 82 01 00 00 -> 0x0402F120
    const std::array<vise_port::CallSiteSpec, 2> specs = {{
        {phone_flow_app_call_rva,
         {0xE8u, 0xC5u, 0x2Fu, 0x27u, 0x02u},
         reinterpret_cast<void*>(&vise::core::game_ui_phone_flow_start),
         &vise::core::game_ui_phone_flow_original()},
        {phone_flow_child_jmp_rva,
         {0xE9u, 0x82u, 0x01u, 0x00u, 0x00u},
         reinterpret_cast<void*>(&vise::core::game_ui_phone_flow_start),
         &vise::core::game_ui_phone_flow_original()},
    }};
    std::vector<vise_port::PreparedCallSite> prepared;
    const auto prep = vise_port::prepare_call_site_group(host->memory, host->hooks, setup.image_base, specs, prepared);
    if (!prep.ok()) {
        (void)vise::core::game_ui_phone_flow_stop();
        log_line(VISE_LOG_WARN, std::string("game ui: phone flow hook not installed: ") +
                                    vise_port::call_site_error_text(prep.error));
        return;
    }
    const auto staged = vise_port::stage_call_site_group(host->hooks, prepared);
    if (!staged.ok()) {
        // Unpublish so any already-staged site passes straight through to the original target.
        (void)vise::core::game_ui_phone_flow_stop();
        std::string msg = std::string("game ui: phone flow hook not installed: ") +
                          vise_port::call_site_error_text(staged.error);
        if (staged.staged > 0u)
            msg += " (left site 0x01DBC156 staged in pass-through mode)";
        log_line(VISE_LOG_WARN, msg);
        return;
    }
    log_line(VISE_LOG_INFO, "game ui: phone flow hook installed (call sites: 0x01DBC156, 0x0402EF99)");
}

} // namespace

void phone_social_init(const PhoneSocialSetup& setup) noexcept
{
    g_state.log = setup.log;
    g_state.registry = setup.registry;
    g_phone_pad_slot = phone_host_pad_slots;
    if (!setup.registry)
        return;
    try {
        register_comms(*setup.registry, setup.game_ui);
    } catch (...) {
        g_state.comms.reset();
        log_line(VISE_LOG_WARN, "phone comms: registration failed");
    }
    register_social(setup, *setup.registry);
    if (g_state.comms)
        bind_comms_hooks(setup);
    install_focus_pick(setup);
    install_phone_flow(setup);
}

void phone_social_stop_ui() noexcept
{
    // Staged phone_flow call sites stay patched for the session and pass through once
    // game_ui_phone_flow_stop() unpublishes the runtime.
    // UI threads may still be in the pick: the host keeps its original callable.
    if (void* const site = g_state.focus_pick_site) {
        (void)pengvin_vise_remove_detour(site);
        g_state.focus_pick_site = nullptr;
    }
}

void phone_social_shutdown_comms() noexcept
{
    if (g_state.sound_registered && g_state.registry)
        (void)g_state.registry->unregister_native(phone_play_sound_native_hash);
    g_state.sound_registered = false;
    if (g_state.comms_registered && g_state.registry) {
        for (const uint64_t hash : {
                 vise::core::phone_notify_native_hash,
                 vise::core::sms_send_native_hash,
                 vise::core::sms_set_replies_native_hash,
                 vise::core::sms_poll_reply_native_hash,
                 vise::core::sms_clear_thread_native_hash,
                 vise::core::phone_incoming_call_native_hash,
                 vise::core::phone_call_state_native_hash,
                 vise::core::phone_end_call_native_hash,
             })
            (void)g_state.registry->unregister_native(hash);
    }
    g_state.comms_registered = false;
    // ~PhoneCommsNative: phone_comms_shutdown ends a live call screen and withdraws the labels.
    g_state.comms.reset();
    g_state.live = {};
}

void phone_social_shutdown() noexcept
{
    phone_social_stop_ui();
    phone_social_shutdown_comms();
    if (g_state.social_registered && g_state.registry) {
        for (const uint64_t hash : {
                 vise::core::social_register_profile_hash,
                 vise::core::social_add_post_hash,
                 vise::core::social_add_comment_hash,
                 vise::core::social_set_like_hash,
                 vise::core::social_poll_event_hash,
                 vise::core::social_clear_hash,
                 vise::core::social_snapshot_hash,
                 vise::core::social_remove_hash,
                 vise::core::social_set_image_hash,
                 vise::core::social_set_interact_hash,
             })
            (void)g_state.registry->unregister_native(hash);
    }
    g_state.social_registered = false;
    // ~SocialFeed: detach_bridge, then shutdown stores the player's likes and comments.
    g_state.social.reset();
    g_state.registry = nullptr;
    g_state.log = nullptr;
}

} // namespace vise::port

// The phone's page keys for game_ui.cpp's phone_nav_tick (game thread).
extern "C" {

bool pengvin_vise_phone_window_in_front() noexcept
{
    return vise::port::phone_host_window_in_front(pengvin_vise_host());
}

bool pengvin_vise_phone_key_down(int virtual_key) noexcept
{
    return vise::port::phone_host_key_down(pengvin_vise_host(), virtual_key);
}

bool pengvin_vise_phone_pad(vise::core::GameUiPhonePad* out) noexcept
{
    if (!out)
        return false;
    return vise::port::phone_host_pad(pengvin_vise_host(), vise::port::g_phone_pad_slot, *out);
}

} // extern "C"
