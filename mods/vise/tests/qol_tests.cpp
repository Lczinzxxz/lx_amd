// The QoL worker's decisions (port/qol_logic.hpp, upstream qol_worker.cpp v0.9.7) off-game:
// controller and keyboard/mouse activity, the cursor's state, the title screen's sample grid and
// colour test, and the skip's try/timing state machine. Run by tests/qol.rs.

#include "qol_logic.hpp"

#include <cstdint>
#include <cstring>
#include <string>
#include <utility>

namespace {

namespace q = vise::port::qol;

#define CHECK(cond)                                                                              \
    do {                                                                                         \
        if (!(cond))                                                                             \
            return std::string(__func__) + ":" + std::to_string(__LINE__) + ": " #cond;          \
    } while (false)

uint64_t sig_of(const q::PadSample& pad, uint32_t slot = 0)
{
    q::PadSignature s;
    s.add(slot, pad);
    return s.value();
}

q::PadSample connected()
{
    q::PadSample p;
    p.connected = true;
    return p;
}

// Sticks count past XInput's 7500 of 32767, triggers past 40 of 255; a missing pad adds nothing.
std::string pad_signature_quantizes_as_xinput()
{
    const uint64_t empty = q::PadSignature{}.value();
    const uint64_t rest = sig_of(connected());
    CHECK(rest != empty); // a connected pad at rest is mixed in (its slot and zero state)

    q::PadSample gone;
    gone.buttons = q::kPadABit;
    gone.left_x = 1.0f;
    CHECK(sig_of(gone) == empty);

    q::PadSample p = connected();
    p.left_x = 0.22f; // 7209: inside the dead zone
    CHECK(sig_of(p) == rest);
    p.left_x = 0.24f; // 7864: out of it
    CHECK(sig_of(p) != rest);

    p = connected();
    p.right_y = -0.22f;
    CHECK(sig_of(p) == rest);
    p.right_y = -0.24f;
    CHECK(sig_of(p) != rest);

    p = connected();
    p.left_trigger = 40.0f / 255.0f;
    CHECK(sig_of(p) == rest);
    p.left_trigger = 41.0f / 255.0f;
    CHECK(sig_of(p) != rest);

    // Kept to the top bits: two stick values in one 1024 step read the same.
    q::PadSample a = connected();
    q::PadSample b = connected();
    a.left_y = 16384.0f / 32767.0f;
    b.left_y = 16384.0f / 32767.0f + 500.0f / 32767.0f;
    CHECK(sig_of(a) == sig_of(b));

    p = connected();
    p.buttons = q::kPadABit;
    CHECK(sig_of(p) != rest);
    // The same pad on another slot reads differently.
    CHECK(sig_of(connected(), 1) != rest);
    return {};
}

// GetLastInputInfo's tick: every key edge but the pad's VK_GAMEPAD_* ones, and every mouse report
// that moves, scrolls or changes a button.
std::string kbm_counter_counts_input_only()
{
    q::KbmCounter k;
    k.on_key(0x41u);
    CHECK(k.events() == 1u);
    k.on_key(0x41u); // a repeat is input too
    CHECK(k.events() == 2u);
    k.on_key(0xC3u); // VK_GAMEPAD_A
    k.on_key(0xDAu); // VK_GAMEPAD_RIGHT_THUMBSTICK_LEFT
    CHECK(k.events() == 2u);
    k.on_key(0xC2u);
    k.on_key(0xDBu);
    CHECK(k.events() == 4u);

    k.on_mouse(0u, 0, 0, 0); // an idle report
    CHECK(k.events() == 4u);
    k.on_mouse(0u, 3, 0, 0);
    CHECK(k.events() == 5u);
    k.on_mouse(0u, 0, 0, -1);
    CHECK(k.events() == 6u);
    k.on_mouse(1u, 0, 0, 0); // left down
    CHECK(k.events() == 7u);
    k.on_mouse(1u, 0, 0, 0); // still held: no new input
    CHECK(k.events() == 7u);
    k.on_mouse(0u, 0, 0, 0); // released
    CHECK(k.events() == 8u);

    const uint64_t base = q::kbm_signature(8u, true, 10.0f, 20.0f, 0u);
    CHECK(q::kbm_signature(8u, true, 10.0f, 20.0f, 0u) == base);
    CHECK(q::kbm_signature(9u, true, 10.0f, 20.0f, 0u) != base);
    CHECK(q::kbm_signature(8u, true, 11.0f, 20.0f, 0u) != base);
    CHECK(q::kbm_signature(8u, true, 10.0f, 21.0f, 0u) != base);
    CHECK(q::kbm_signature(8u, true, 10.0f, 20.0f, 2u) != base);
    CHECK(q::kbm_signature(8u, false, 0.0f, 0.0f, 0u) != base);
    return {};
}

// Upstream: first reading is the baseline; direct mouse motion wins over simultaneous pad noise;
// otherwise a pad change activates, else a KBM change deactivates.
std::string activity_follows_the_last_device()
{
    q::ActivityTracker t;
    CHECK(!t.update(100u, 200u)); // baseline, whatever it reads
    CHECK(!t.update(100u, 200u));
    CHECK(t.update(100u, 201u)); // pad moved
    CHECK(t.update(100u, 201u)); // nothing moved: stays
    CHECK(!t.update(101u, 201u)); // keyboard or mouse
    CHECK(!t.update(101u, 201u));
    CHECK(t.update(102u, 202u, false)); // keyboard + pad without direct mouse motion: pad wins
    CHECK(t.pad_active());
    CHECK(!t.update(103u, 203u, true)); // direct mouse motion + pad noise: mouse wins
    CHECK(!t.pad_active());
    return {};
}

std::string cursor_is_told_only_on_change()
{
    q::CursorState c;
    CHECK(!c.change(false)); // shown from the start: nothing to send
    CHECK(c.change(true));
    CHECK(c.hidden());
    CHECK(!c.change(true));
    CHECK(c.change(false));
    CHECK(!c.hidden());
    CHECK(!c.release()); // shown: nothing to restore
    CHECK(c.change(true));
    CHECK(c.release());
    CHECK(!c.hidden());
    return {};
}

// Upstream's 0.9.10 inset 3x3 interior grid: xs = {12%, 50%, 88%}, ys = {14%, 46%, 78%}.
std::string title_points_are_upstreams_grid()
{
    q::Point p[q::kTitlePoints];
    CHECK(q::title_points(1920u, 1080u, p));
    const int want[9][2] = {{230, 151},  {960, 151},  {1689, 151}, {230, 496}, {960, 496},
                            {1689, 496}, {230, 842},  {960, 842},  {1689, 842}};
    for (int i = 0; i < 9; ++i) {
        CHECK(p[i].x == want[i][0]);
        CHECK(p[i].y == want[i][1]);
    }
    CHECK(q::title_points(2560u, 1440u, p));
    CHECK(p[8].x == 2252 && p[8].y == 1123);
    CHECK(p[4].x == 1280 && p[4].y == 662);
    CHECK(q::title_points(200u, 200u, p));
    CHECK(p[0].x == 24 && p[0].y == 28);
    CHECK(p[8].x == 176 && p[8].y == 156);
    CHECK(!q::title_points(199u, 1080u, p));
    CHECK(!q::title_points(1920u, 199u, p));
    return {};
}

void fill(uint8_t* rgba, uint32_t i, uint8_t r, uint8_t g, uint8_t b, uint8_t a = 255u)
{
    rgba[i * 4u + 0u] = r;
    rgba[i * 4u + 1u] = g;
    rgba[i * 4u + 2u] = b;
    rgba[i * 4u + 3u] = a;
}

// 6 of 9 blue-biased points matching near SDR (32,32,44 +-16/18) or dark slate.
std::string title_colour_needs_seven_of_nine()
{
    uint8_t rgba[36];
    for (uint32_t i = 0; i < 9; ++i)
        fill(rgba, i, 32, 32, 44);
    CHECK(q::title_screen_matches(rgba, 9));
    fill(rgba, 0, 0, 0, 0, 0); // a black bar
    fill(rgba, 1, 200, 200, 200);
    fill(rgba, 2, 44, 32, 32); // blue and red swapped: no match (6 of 9 left -> still matches)
    CHECK(q::title_screen_matches(rgba, 9));
    fill(rgba, 3, 32, 32, 32); // neutral grey rejected by blue-bias check (5 of 9 left -> fails)
    CHECK(!q::title_screen_matches(rgba, 9));

    for (uint32_t i = 0; i < 9; ++i)
        fill(rgba, i, 48, 48, 62); // near_sdr outer edge (+16, +16, +18) with blue bias
    CHECK(q::title_screen_matches(rgba, 9));
    for (uint32_t i = 0; i < 9; ++i)
        fill(rgba, i, 68, 66, 90); // dark_slate branch (r in [12,72], |r-g|<=10, b<=96, blue bias)
    CHECK(q::title_screen_matches(rgba, 9));
    for (uint32_t i = 0; i < 9; ++i)
        fill(rgba, i, 32, 32, 35); // insufficient blue bias (b < r + 4)
    CHECK(!q::title_screen_matches(rgba, 9));
    for (uint32_t i = 0; i < 9; ++i)
        fill(rgba, i, 80, 80, 96); // too bright for both branches
    CHECK(!q::title_screen_matches(rgba, 9));
    CHECK(q::pixel_matches_title(16, 16, 26));
    CHECK(!q::pixel_matches_title(32, 32, 32));
    return {};
}

constexpr uint64_t T0 = 5'000'000u; // a tick count well past boot, as GetTickCount64

// Flat 1000 ms before the first try, 1500 ms between tries; pad A each try, keys from the third.
std::string title_tries_follow_upstreams_timing()
{
    q::TitleWatcher w(true);
    CHECK(!w.done());
    w.note_window(T0);
    q::TitleAction a = w.on_sample(T0, true, true);
    CHECK(a.log_detected);
    CHECK(!a.press_pad_a && !a.tap_keys);
    a = w.on_sample(T0 + 999, true, true);
    CHECK(!a.log_detected); // logged once
    CHECK(!a.press_pad_a && !a.tap_keys);
    a = w.on_sample(T0 + 1000, true, true);
    CHECK(a.press_pad_a && a.pad_until == T0 + 1000 + q::kPadHoldMs);
    CHECK(!a.tap_keys);
    CHECK(w.tries() == 1u);
    a = w.on_sample(T0 + 2499, true, true);
    CHECK(!a.press_pad_a && !a.tap_keys);
    a = w.on_sample(T0 + 2500, true, true);
    CHECK(a.press_pad_a && !a.tap_keys);
    a = w.on_sample(T0 + 4000, true, true);
    CHECK(a.press_pad_a && a.tap_keys); // third try: keyboard too
    CHECK(w.tries() == 3u);
    a = w.on_sample(T0 + 4033, false, true); // the title screen went away after a try
    CHECK(a.log_finished);
    CHECK(w.done());
    a = w.on_sample(T0 + 6000, true, true);
    CHECK(!a.log_detected && !a.press_pad_a && !a.tap_keys && !a.log_finished);
    return {};
}

// Without the pad route upstream taps the keys on every try.
std::string title_without_pad_filter_taps_keys()
{
    q::TitleWatcher w(true);
    w.note_window(T0);
    (void)w.on_sample(T0, true, false);
    const q::TitleAction a = w.on_sample(T0 + 1000, true, false);
    CHECK(a.tap_keys);
    CHECK(!a.press_pad_a);
    return {};
}

// At most 12 tries; leaving the flat screen before any try restarts its 1000 ms and does not finish.
std::string title_tries_are_capped_and_flat_restarts()
{
    q::TitleWatcher w(true);
    w.note_window(T0);
    uint32_t presses = 0;
    for (uint64_t t = T0; t < T0 + 60'000; t += 33) {
        if (w.on_sample(t, true, true).press_pad_a)
            ++presses;
    }
    CHECK(presses == q::kTitleMaxTries);
    CHECK(!w.done()); // still flat: waits for the screen to go

    q::TitleWatcher v(true);
    v.note_window(T0);
    (void)v.on_sample(T0, true, true);
    q::TitleAction a = v.on_sample(T0 + 500, false, true);
    CHECK(!a.log_finished && !v.done()); // seen, but no try yet
    (void)v.on_sample(T0 + 600, true, true);
    a = v.on_sample(T0 + 1500, true, true); // only 900 ms flat since it came back
    CHECK(!a.press_pad_a);
    a = v.on_sample(T0 + 1600, true, true);
    CHECK(a.press_pad_a);
    return {};
}

// Never flat: the watcher gives up 180 s after the window first showed.
std::string title_gives_up_after_three_minutes()
{
    q::TitleWatcher w(true);
    w.note_window(T0);
    w.note_window(T0 + 50'000); // only the first sighting counts
    q::TitleAction a = w.on_sample(T0 + 179'999, false, true);
    CHECK(!a.log_finished && !w.done());
    a = w.on_sample(T0 + 180'000, false, true);
    CHECK(a.log_finished && w.done());

    q::TitleWatcher off(false);
    CHECK(off.done());
    a = off.on_sample(T0, true, true);
    CHECK(!a.log_detected && !a.press_pad_a && !a.tap_keys);

    q::TitleWatcher g(true);
    CHECK(g.gameplay_started());
    CHECK(g.done());
    CHECK(!g.gameplay_started()); // logged once
    return {};
}

// The pad A hold: ORed into connected readings until the first pass at or after pad_until.
std::string pad_pulse_holds_a_until_due()
{
    q::PadPulse p;
    uint32_t buttons = 0x10u;
    p.apply(true, buttons);
    CHECK(buttons == 0x10u);
    p.press(q::kPadABit, T0 + 150);
    p.apply(true, buttons);
    CHECK(buttons == (0x10u | q::kPadABit));
    uint32_t idle = 0u;
    p.apply(false, idle); // no reading without a pad
    CHECK(idle == 0u);
    p.expire(T0 + 149);
    CHECK(p.bits() == q::kPadABit);
    p.expire(T0 + 150);
    CHECK(p.bits() == 0u);
    buttons = 0u;
    p.apply(true, buttons);
    CHECK(buttons == 0u);
    p.press(q::kPadABit, T0 + 300);
    p.clear();
    CHECK(p.bits() == 0u);
    return {};
}

thread_local std::string g_failure;

} // namespace

extern "C" const char* vise_qol_test(const char* name)
{
    using Case = std::string (*)();
    static const std::pair<const char*, Case> cases[] = {
        {"pad_signature_quantizes_as_xinput", &pad_signature_quantizes_as_xinput},
        {"kbm_counter_counts_input_only", &kbm_counter_counts_input_only},
        {"activity_follows_the_last_device", &activity_follows_the_last_device},
        {"cursor_is_told_only_on_change", &cursor_is_told_only_on_change},
        {"title_points_are_upstreams_grid", &title_points_are_upstreams_grid},
        {"title_colour_needs_seven_of_nine", &title_colour_needs_seven_of_nine},
        {"title_tries_follow_upstreams_timing", &title_tries_follow_upstreams_timing},
        {"title_without_pad_filter_taps_keys", &title_without_pad_filter_taps_keys},
        {"title_tries_are_capped_and_flat_restarts", &title_tries_are_capped_and_flat_restarts},
        {"title_gives_up_after_three_minutes", &title_gives_up_after_three_minutes},
        {"pad_pulse_holds_a_until_due", &pad_pulse_holds_a_until_due},
    };
    for (const auto& [case_name, run] : cases) {
        if (std::strcmp(case_name, name) == 0) {
            g_failure = run();
            return g_failure.empty() ? nullptr : g_failure.c_str();
        }
    }
    g_failure = std::string("no case ") + name;
    return g_failure.c_str();
}
