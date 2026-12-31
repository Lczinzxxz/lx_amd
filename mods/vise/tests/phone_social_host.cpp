// Cases for tests/phone_social.rs: the page keys port/phone_social_platform.hpp reads from a fake
// PengVIn host for game_ui.cpp's phone_nav_tick, and core_dll.cpp's phone comms hooks that go
// through the game UI api, against a fake api.
#include "phone_social_platform.hpp"

#include <cstdint>
#include <cstring>
#include <mutex>
#include <string>

namespace {

using vise::core::GameUiPhonePad;
using vise::port::phone_host_pad_slots;

std::string g_failure;

#define CHECK(cond)                                                                        \
    do {                                                                                   \
        if (!(cond)) {                                                                     \
            g_failure = std::string(__FILE__) + ":" + std::to_string(__LINE__) + ": " #cond; \
            return false;                                                                  \
        }                                                                                  \
    } while (0)

// ---- Fake host input ----

struct FakeInput {
    bool connected[4] = {};
    pengvin_pad_t pads[4] = {};
    uint32_t pad_reads = 0u;
    uint32_t last_slot_read = 99u;
    bool keys[256] = {};
    int last_key = -1;
    bool focused = true;
};
FakeInput g_input;

bool fake_pad_state(uint32_t slot, pengvin_pad_t* out)
{
    ++g_input.pad_reads;
    g_input.last_slot_read = slot;
    if (slot >= 4u || !g_input.connected[slot])
        return false;
    *out = g_input.pads[slot];
    return true;
}

bool fake_is_key_down(uint8_t vk)
{
    g_input.last_key = vk;
    return g_input.keys[vk];
}

bool fake_window_focused()
{
    return g_input.focused;
}

pengvin_host_api_t make_host()
{
    g_input = FakeInput{};
    pengvin_host_api_t host{};
    host.size = sizeof(host);
    host.input.pad_state = &fake_pad_state;
    host.input.is_key_down = &fake_is_key_down;
    host.input.window_focused = &fake_window_focused;
    return host;
}

bool pad_maps_dpad_and_left_stick_as_xinput()
{
    const pengvin_host_api_t host = make_host();
    g_input.connected[0] = true;
    g_input.pads[0].buttons = PENGVIN_PAD_DPAD_UP | PENGVIN_PAD_A | PENGVIN_PAD_DPAD_LEFT;
    g_input.pads[0].left_x = -0.5f;
    g_input.pads[0].left_y = 1.0f;
    g_input.pads[0].right_y = -1.0f;
    uint32_t slot = phone_host_pad_slots;
    GameUiPhonePad pad{0xFFFFu, 7, 7};
    CHECK(vise::port::phone_host_pad(&host, slot, pad));
    CHECK(slot == 0u);
    // Only the D-pad's up and down are page keys; A and Left do not show up as them.
    CHECK(pad.buttons == 0x0001u);
    CHECK(pad.stick_x == -16383);
    CHECK(pad.stick_y == 32767);

    g_input.pads[0].buttons = PENGVIN_PAD_DPAD_DOWN;
    g_input.pads[0].left_x = 4.0f; // past the end: clamped as XInput's range ends
    g_input.pads[0].left_y = -1.0f;
    CHECK(vise::port::phone_host_pad(&host, slot, pad));
    CHECK(pad.buttons == 0x0002u);
    CHECK(pad.stick_x == 32767);
    CHECK(pad.stick_y == -32767);
    return true;
}

bool pad_keeps_the_slot_read_last_and_finds_the_next()
{
    const pengvin_host_api_t host = make_host();
    g_input.connected[2] = true;
    g_input.connected[3] = true;
    g_input.pads[2].buttons = PENGVIN_PAD_DPAD_UP;
    g_input.pads[3].buttons = PENGVIN_PAD_DPAD_DOWN;
    uint32_t slot = phone_host_pad_slots;
    GameUiPhonePad pad{};
    // No slot yet: the first that answers.
    CHECK(vise::port::phone_host_pad(&host, slot, pad));
    CHECK(slot == 2u);
    CHECK(pad.buttons == 0x0001u);
    // The pad read last is read first, and alone, while it answers.
    slot = 3u;
    g_input.pad_reads = 0u;
    CHECK(vise::port::phone_host_pad(&host, slot, pad));
    CHECK(slot == 3u);
    CHECK(pad.buttons == 0x0002u);
    CHECK(g_input.pad_reads == 1u);
    // It went away: the next scan finds slot 2 again.
    g_input.connected[3] = false;
    CHECK(vise::port::phone_host_pad(&host, slot, pad));
    CHECK(slot == 2u);
    // None: false, and no slot kept.
    g_input.connected[2] = false;
    CHECK(!vise::port::phone_host_pad(&host, slot, pad));
    CHECK(slot == phone_host_pad_slots);
    // A host without pads.
    pengvin_host_api_t no_pads = host;
    no_pads.input.pad_state = nullptr;
    slot = 1u;
    CHECK(!vise::port::phone_host_pad(&no_pads, slot, pad));
    CHECK(slot == phone_host_pad_slots);
    return true;
}

bool keys_and_window_come_from_the_host()
{
    pengvin_host_api_t host = make_host();
    g_input.keys[0x28] = true; // VK_DOWN
    CHECK(vise::port::phone_host_key_down(&host, 0x28));
    CHECK(g_input.last_key == 0x28);
    CHECK(!vise::port::phone_host_key_down(&host, 0x26)); // VK_UP is up
    CHECK(g_input.last_key == 0x26);
    CHECK(!vise::port::phone_host_key_down(&host, 0x128)); // not a virtual key
    CHECK(!vise::port::phone_host_key_down(nullptr, 0x28));

    CHECK(vise::port::phone_host_window_in_front(&host));
    g_input.focused = false;
    CHECK(!vise::port::phone_host_window_in_front(&host));
    // A host that cannot tell: the keys are read, as upstream without GetForegroundWindow.
    host.input.window_focused = nullptr;
    CHECK(vise::port::phone_host_window_in_front(&host));
    return true;
}

// ---- Fake game UI api ----

struct FakeUi {
    vise_status_t status = VISE_OK;
    uint32_t id = 0u;
    void* ctx = nullptr;
    std::string title, body, caller, status_text;
    int32_t notice_kind = -1;
    float seconds = 0.0f;
    uint64_t picture = 99u, icon = 0u, background = 99u;
    int32_t state = -1;
    uint32_t screen = 0u;
    uint32_t calls = 0u;
};
FakeUi g_ui;
int g_ctx_tag = 0;

vise_status_t VISE_CALL fake_feed_post(void* ctx, const char* title, const char* body, uint64_t picture,
                                       uint32_t* out_id)
{
    ++g_ui.calls;
    g_ui.ctx = ctx;
    g_ui.title = title;
    g_ui.body = body;
    g_ui.picture = picture;
    *out_id = g_ui.id;
    return g_ui.status;
}

vise_status_t VISE_CALL fake_call_show(void* ctx, const char* caller, const char* status_text, uint64_t icon,
                                       uint64_t background, int32_t state, uint32_t* out_id)
{
    ++g_ui.calls;
    g_ui.ctx = ctx;
    g_ui.caller = caller;
    g_ui.status_text = status_text ? status_text : "(null)";
    g_ui.icon = icon;
    g_ui.background = background;
    g_ui.state = state;
    *out_id = g_ui.id;
    return g_ui.status;
}

vise_status_t VISE_CALL fake_call_update(void* ctx, uint32_t id, const char* caller, const char* status_text,
                                         uint64_t icon, uint64_t background, int32_t state)
{
    ++g_ui.calls;
    g_ui.ctx = ctx;
    g_ui.screen = id;
    g_ui.caller = caller ? caller : "(null)";
    g_ui.status_text = status_text ? status_text : "(null)";
    g_ui.icon = icon;
    g_ui.background = background;
    g_ui.state = state;
    return g_ui.status;
}

vise_status_t VISE_CALL fake_call_end(void* ctx, uint32_t id)
{
    ++g_ui.calls;
    g_ui.ctx = ctx;
    g_ui.screen = id;
    return g_ui.status;
}

vise_status_t VISE_CALL fake_notice_show(void* ctx, int32_t kind, const char* title,
                                         const char* body, uint64_t picture, float seconds,
                                         const char* const* options, uint32_t option_count, uint32_t* out_id)
{
    ++g_ui.calls;
    g_ui.ctx = ctx;
    g_ui.notice_kind = kind;
    g_ui.title = title;
    g_ui.body = body;
    g_ui.picture = picture;
    g_ui.seconds = options == nullptr && option_count == 0u ? seconds : -1.0f;
    *out_id = g_ui.id;
    return g_ui.status;
}

vise_gameui_api_v1 make_api()
{
    g_ui = FakeUi{};
    vise_gameui_api_v1 api{};
    api.size = sizeof(api);
    api.ctx = &g_ctx_tag;
    api.phone_feed_post = &fake_feed_post;
    api.phone_call_show = &fake_call_show;
    api.phone_call_update = &fake_call_update;
    api.phone_call_end = &fake_call_end;
    api.notice_show = &fake_notice_show;
    return api;
}

bool feed_posts_through_the_api()
{
    const vise_gameui_api_v1 api = make_api();
    vise::port::PhoneCommsLive live{};
    live.ui = &api;
    g_ui.id = 17u;
    CHECK(vise::port::phone_comms_post_feed(&live, 0u, "Lucia", "on my way", 3u, 7u, 9u) == 17u);
    CHECK(g_ui.ctx == &g_ctx_tag);
    CHECK(g_ui.title == "Lucia");
    CHECK(g_ui.body == "on my way");
    CHECK(g_ui.picture == 0u); // no picture, whatever the caller's
    // A post the feed turns down, or one it gives no id: none.
    g_ui.status = VISE_ERR_UNAVAILABLE;
    CHECK(vise::port::phone_comms_post_feed(&live, 0u, "a", "b", 0u, 7u, 9u) == 0u);
    g_ui.status = VISE_OK;
    g_ui.id = 0u;
    CHECK(vise::port::phone_comms_post_feed(&live, 0u, "a", "b", 0u, 7u, 9u) == 0u);
    // Missing text or api: the api is not called.
    g_ui.calls = 0u;
    CHECK(vise::port::phone_comms_post_feed(&live, 0u, nullptr, "b", 0u, 7u, 9u) == 0u);
    CHECK(vise::port::phone_comms_post_feed(&live, 0u, "a", nullptr, 0u, 7u, 9u) == 0u);
    vise::port::PhoneCommsLive no_ui{};
    CHECK(vise::port::phone_comms_post_feed(&no_ui, 0u, "a", "b", 0u, 7u, 9u) == 0u);
    CHECK(g_ui.calls == 0u);
    return true;
}

bool notifications_fall_back_to_a_card()
{
    vise_gameui_api_v1 api = make_api();
    vise::port::PhoneCommsLive live{};
    live.ui = &api;
    g_ui.id = 21u;
    uint32_t id = 0u;
    CHECK(vise::port::phone_comms_notice_card(live, "Lucia", "on my way", 0xABCDu, 2500u, id) == VISE_OK);
    CHECK(id == 21u);
    CHECK(g_ui.notice_kind == VISE_GAMEUI_NOTICE_CARD);
    CHECK(g_ui.title == "Lucia" && g_ui.body == "on my way");
    CHECK(g_ui.picture == 0xABCDu);
    CHECK(g_ui.seconds == 2.5f);
    CHECK(vise::port::phone_comms_notice_card(live, "a", "b", 0u, 0u, id) == VISE_OK);
    CHECK(g_ui.seconds == 4.0f); // the phone's own default
    api.notice_show = nullptr;
    CHECK(vise::port::phone_comms_notice_card(live, "a", "b", 0u, 0u, id) == VISE_ERR_NOT_FOUND);
    return true;
}

bool call_screens_go_through_the_api()
{
    const vise_gameui_api_v1 api = make_api();
    vise::port::PhoneCommsLive live{};
    live.ui = &api;
    g_ui.id = 5u;
    CHECK(vise::port::phone_comms_call_show(&live, "Jason", "calling", 0xABCDu) == 5u);
    CHECK(g_ui.caller == "Jason");
    CHECK(g_ui.status_text == "calling");
    CHECK(g_ui.icon == 0xABCDu);
    CHECK(g_ui.background == 0u);
    CHECK(g_ui.state == VISE_GAMEUI_PHONE_CALL_RINGING);
    // A screen the surface cannot show still has its id; any other refusal has none.
    g_ui.status = VISE_ERR_UNAVAILABLE;
    CHECK(vise::port::phone_comms_call_show(&live, "Jason", nullptr, 0u) == 5u);
    g_ui.status = VISE_ERR_INVALID_ARG;
    CHECK(vise::port::phone_comms_call_show(&live, "Jason", nullptr, 0u) == 0u);
    g_ui.calls = 0u;
    CHECK(vise::port::phone_comms_call_show(&live, nullptr, "x", 0u) == 0u);
    CHECK(g_ui.calls == 0u);

    g_ui.status = VISE_OK;
    CHECK(vise::port::phone_comms_call_update(&live, 9u, "Jason", "connected", VISE_GAMEUI_PHONE_CALL_CONNECTED));
    CHECK(g_ui.screen == 9u);
    CHECK(g_ui.status_text == "connected");
    CHECK(g_ui.icon == 0u);
    CHECK(g_ui.background == 0u);
    CHECK(g_ui.state == VISE_GAMEUI_PHONE_CALL_CONNECTED);
    g_ui.status = VISE_ERR_UNAVAILABLE;
    CHECK(vise::port::phone_comms_call_update(&live, 9u, nullptr, nullptr, 3));
    g_ui.status = VISE_ERR_NOT_FOUND;
    CHECK(!vise::port::phone_comms_call_update(&live, 9u, nullptr, nullptr, 3));
    g_ui.calls = 0u;
    CHECK(!vise::port::phone_comms_call_update(&live, 0u, nullptr, nullptr, 3));
    CHECK(g_ui.calls == 0u);

    g_ui.status = VISE_OK;
    CHECK(vise::port::phone_comms_call_end(&live, 4u));
    CHECK(g_ui.screen == 4u);
    g_ui.status = VISE_ERR_UNAVAILABLE;
    CHECK(vise::port::phone_comms_call_end(&live, 4u));
    g_ui.status = VISE_ERR_NOT_FOUND;
    CHECK(!vise::port::phone_comms_call_end(&live, 4u));
    g_ui.calls = 0u;
    CHECK(!vise::port::phone_comms_call_end(&live, 0u));
    vise::port::PhoneCommsLive no_ui{};
    CHECK(!vise::port::phone_comms_call_end(&no_ui, 4u));
    CHECK(g_ui.calls == 0u);
    return true;
}

} // namespace

// nullptr when the named case passes, else what failed.
extern "C" const char* vise_phone_social_test(const char* name)
{
    static std::mutex serial;
    std::lock_guard<std::mutex> lock(serial);
    struct Entry {
        const char* name;
        bool (*run)();
    };
    static const Entry kCases[] = {
        {"pad_maps_dpad_and_left_stick_as_xinput", &pad_maps_dpad_and_left_stick_as_xinput},
        {"pad_keeps_the_slot_read_last_and_finds_the_next", &pad_keeps_the_slot_read_last_and_finds_the_next},
        {"keys_and_window_come_from_the_host", &keys_and_window_come_from_the_host},
        {"feed_posts_through_the_api", &feed_posts_through_the_api},
        {"notifications_fall_back_to_a_card", &notifications_fall_back_to_a_card},
        {"call_screens_go_through_the_api", &call_screens_go_through_the_api},
    };
    g_failure.clear();
    for (const auto& c : kCases) {
        if (std::strcmp(c.name, name) == 0)
            return c.run() ? nullptr : g_failure.c_str();
    }
    g_failure = std::string("no case ") + name;
    return g_failure.c_str();
}
