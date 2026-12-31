// Unit tests for GamepadNavPoller's external-hotkey mode (PengVIn owns the controller menu toggle)
// and held-button suppression after an external toggle.

#include <cstdio>

#include "input_nav.hpp"

namespace {

int g_failures = 0;

void check(bool cond, const char* expr, int line)
{
    if (!cond) {
        std::fprintf(stderr, "menu_pad_nav_tests:%d: FAILED: %s\n", line, expr);
        ++g_failures;
    }
}

#define CHECK(expr) check((expr), #expr, __LINE__)

void test_external_mode_never_triggers_internal_toggle()
{
    using namespace vise_menu;
    GamepadNavPoller pad{};

    // None of the legacy internal chords may toggle the menu when PengVIn owns the hotkey.
    const std::uint16_t legacy_chords[] = {
        static_cast<std::uint16_t>(kXInputRightShoulder | kXInputDpadLeft),
        static_cast<std::uint16_t>(kXInputRightShoulder | kXInputA),
        static_cast<std::uint16_t>(kXInputLeftShoulder | kXInputDpadLeft),
        static_cast<std::uint16_t>(kXInputLeftShoulder | kXInputDpadRight),
    };

    std::int64_t t = 1000;
    for (const std::uint16_t mask : legacy_chords) {
        const auto closed_act = pad.poll(mask, /*menu_open=*/false, true, kGamepadComboExternal, t);
        CHECK(!closed_act.toggle);
        CHECK(!closed_act.any());
        t += 50;

        const auto open_act = pad.poll(mask, /*menu_open=*/true, true, kGamepadComboExternal, t);
        CHECK(!open_act.toggle);
        t += 50;

        (void)pad.poll(0u, /*menu_open=*/false, true, kGamepadComboExternal, t);
        t += 50;
    }
}

void test_suppress_snapshot_masks_held_toggle_chord_until_release()
{
    using namespace vise_menu;
    GamepadNavPoller pad{};

    // User opens the menu with RB + D-Pad Left (or any rebound chord such as LB + A).
    const GamepadSnapshot open_chord = make_xinput_gamepad_snapshot(
        static_cast<std::uint16_t>(kXInputRightShoulder | kXInputDpadLeft), 0, 0, 0, 0, 0, 0);

    // Host hotkey toggled the menu open while both buttons are still down.
    pad.suppress_snapshot(open_chord);

    // While both buttons remain held, neither D-Pad Left nor RB page-down may fire.
    auto a = pad.poll_snapshot(open_chord, /*menu_open=*/true, true, kGamepadComboExternal, 2000);
    CHECK(!a.any());

    // Releasing D-Pad Left while RB is still held must stay suppressed and must not arm RB tap.
    const GamepadSnapshot rb_only = make_xinput_gamepad_snapshot(kXInputRightShoulder, 0, 0, 0, 0, 0, 0);
    a = pad.poll_snapshot(rb_only, /*menu_open=*/true, true, kGamepadComboExternal, 2030);
    CHECK(!a.any());

    // Releasing RB clears suppression without firing a stray page_down tap.
    const GamepadSnapshot idle = make_xinput_gamepad_snapshot(0u, 0, 0, 0, 0, 0, 0);
    a = pad.poll_snapshot(idle, /*menu_open=*/true, true, kGamepadComboExternal, 2060);
    CHECK(!a.any());

    // Subsequent D-Pad Left press works normally.
    const GamepadSnapshot left = make_xinput_gamepad_snapshot(kXInputDpadLeft, 0, 0, 0, 0, 0, 0);
    a = pad.poll_snapshot(left, /*menu_open=*/true, true, kGamepadComboExternal, 2100);
    CHECK(a.left);
    CHECK(!a.toggle);
}

void test_suppress_snapshot_masks_rebound_lb_a_chord()
{
    using namespace vise_menu;
    GamepadNavPoller pad{};

    // Rebound chord: LB + A. Opening with it must not immediately activate row 0 (select).
    const GamepadSnapshot lb_a = make_xinput_gamepad_snapshot(
        static_cast<std::uint16_t>(kXInputLeftShoulder | kXInputA), 0, 0, 0, 0, 0, 0);
    pad.suppress_snapshot(lb_a);

    auto a = pad.poll_snapshot(lb_a, /*menu_open=*/true, true, kGamepadComboExternal, 3000);
    CHECK(!a.any());

    const GamepadSnapshot idle = make_xinput_gamepad_snapshot(0u, 0, 0, 0, 0, 0, 0);
    a = pad.poll_snapshot(idle, /*menu_open=*/true, true, kGamepadComboExternal, 3050);
    CHECK(!a.any());

    const GamepadSnapshot a_only = make_xinput_gamepad_snapshot(kXInputA, 0, 0, 0, 0, 0, 0);
    a = pad.poll_snapshot(a_only, /*menu_open=*/true, true, kGamepadComboExternal, 3100);
    CHECK(a.select);
    CHECK(!a.toggle);
}

void test_close_chord_suppressed_before_toggle_callback_arrives()
{
    using namespace vise_menu;

    // 1. Default RB + D-Pad Left while menu is open: user holds RB first, then presses D-Pad Left
    // before the script tick drains PengVIn's toggle callback. Must not step left or page down.
    {
        GamepadNavPoller pad{};
        const std::uint16_t bound = static_cast<std::uint16_t>(kXInputRightShoulder | kXInputDpadLeft);

        const GamepadSnapshot rb_only = make_xinput_gamepad_snapshot(kXInputRightShoulder, 0, 0, 0, 0, 0, 0);
        auto a = pad.poll_snapshot(rb_only, /*menu_open=*/true, true, kGamepadComboExternal, 5000);
        CHECK(!a.any());

        // Overlay frame sees RB + Left before toggle_requested_ arrives.
        const GamepadSnapshot rb_left = make_xinput_gamepad_snapshot(bound, 0, 0, 0, 0, 0, 0);
        const std::uint16_t buttons = gamepad_snapshot_to_nav_buttons(rb_left);
        CHECK((buttons & bound) == bound);
        pad.suppress_buttons(bound);
        a = pad.poll_snapshot(rb_left, /*menu_open=*/true, true, kGamepadComboExternal, 5020);
        CHECK(!a.any());

        // Releasing Left then RB must not fire a stray RB page_down tap.
        a = pad.poll_snapshot(rb_only, /*menu_open=*/true, true, kGamepadComboExternal, 5040);
        CHECK(!a.any());
        const GamepadSnapshot idle = make_xinput_gamepad_snapshot(0u, 0, 0, 0, 0, 0, 0);
        a = pad.poll_snapshot(idle, /*menu_open=*/true, true, kGamepadComboExternal, 5060);
        CHECK(!a.any());
    }

    // 2. Rebound RB + A while menu is open: pressing A with RB held must not activate the focused row.
    {
        GamepadNavPoller pad{};
        const std::uint16_t bound = static_cast<std::uint16_t>(kXInputRightShoulder | kXInputA);

        const GamepadSnapshot rb_only = make_xinput_gamepad_snapshot(kXInputRightShoulder, 0, 0, 0, 0, 0, 0);
        auto a = pad.poll_snapshot(rb_only, /*menu_open=*/true, true, kGamepadComboExternal, 6000);
        CHECK(!a.any());

        const GamepadSnapshot rb_a = make_xinput_gamepad_snapshot(bound, 0, 0, 0, 0, 0, 0);
        pad.suppress_buttons(bound);
        a = pad.poll_snapshot(rb_a, /*menu_open=*/true, true, kGamepadComboExternal, 6020);
        CHECK(!a.any());
    }

    // 3. Unbound controller hotkey (bound == 0): RB + Left does not toggle and still lets Left navigate.
    {
        GamepadNavPoller pad{};
        const GamepadSnapshot rb_left = make_xinput_gamepad_snapshot(
            static_cast<std::uint16_t>(kXInputRightShoulder | kXInputDpadLeft), 0, 0, 0, 0, 0, 0);
        const auto a = pad.poll_snapshot(rb_left, /*menu_open=*/true, true, kGamepadComboExternal, 7000);
        CHECK(!a.toggle);
        CHECK(a.left);
    }
}

void test_external_footer_hint_preserves_translations_and_handles_unbound()
{
    using namespace vise_menu;

    // Controller variant in zh-CN preserves translated navigation text and swaps F4/.
    CHECK(format_external_footer_hint(
              "方向键/十字键导航 | 回车/A 选择 | 返回/B | F4/",
              "Insert / RB+DPadLeft",
              true) == "方向键/十字键导航 | 回车/A 选择 | 返回/B | Insert / RB+DPadLeft");

    // Keyboard-only variant in ko-KR preserves translated "숨기기" (Hide) while swapping F4.
    CHECK(format_external_footer_hint(
              "화살표: 이동 | PgUp/PgDn: 빠른 이동 | Enter: 선택 | 뒤로 | F4: 숨기기",
              "Insert",
              false) == "화살표: 이동 | PgUp/PgDn: 빠른 이동 | Enter: 선택 | 뒤로 | Insert: 숨기기");

    // Keyboard-only variant in tr preserves translated "Gizle" (Hide).
    CHECK(format_external_footer_hint(
              "Oklar: Gezin | PgUp/PgDn: Hızlı | Enter: Seç | Geri | F4: Gizle",
              "F9",
              false) == "Oklar: Gezin | PgUp/PgDn: Hızlı | Enter: Seç | Geri | F9: Gizle");

    // Unbound or empty drops the trailing toggle segment cleanly.
    CHECK(format_external_footer_hint(
              "Arrows/D-Pad: Nav | Enter/A: Select | Back/B | F4/",
              "Unbound",
              true) == "Arrows/D-Pad: Nav | Enter/A: Select | Back/B");
    CHECK(format_external_footer_hint(
              "方向键导航 | PgUp/PgDn 翻页 | 回车选择 | 退格返回 | F4 隐藏",
              "",
              false) == "方向键导航 | PgUp/PgDn 翻页 | 回车选择 | 退格返回");
}

void test_windows_internal_combo_unchanged()
{
    using namespace vise_menu;
    GamepadNavPoller pad{};

    const auto a = pad.poll(
        static_cast<std::uint16_t>(kXInputRightShoulder | kXInputDpadLeft),
        /*menu_open=*/false,
        true,
        static_cast<int>(GamepadCombo::RbDpadLeft),
        4000);
    CHECK(a.toggle);
}

} // namespace

extern "C" int vise_menu_pad_nav_tests()
{
    g_failures = 0;
    test_external_mode_never_triggers_internal_toggle();
    test_suppress_snapshot_masks_held_toggle_chord_until_release();
    test_suppress_snapshot_masks_rebound_lb_a_chord();
    test_close_chord_suppressed_before_toggle_callback_arrives();
    test_external_footer_hint_preserves_translations_and_handles_unbound();
    test_windows_internal_combo_unchanged();
    return g_failures == 0 ? 0 : 1;
}
