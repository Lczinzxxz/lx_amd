// port/hud_replay.hpp off-game: end_hud_tick with the sprite bookkeeping pengvin_vise.cpp does around it. Run by
// tests/hud_replay.rs.

#include "hud_replay.hpp"

#include <cstdint>
#include <cstring>
#include <string>
#include <utility>
#include <vector>

namespace {

using vise::port::HudTickEnd;

#define CHECK(cond)                                                                              \
    do {                                                                                         \
        if (!(cond))                                                                             \
            return std::string(__func__) + ":" + std::to_string(__LINE__) + ": " #cond;          \
    } while (false)

using Sprites = std::vector<int>;

// invoke_direct_title_native, pengvin_vise_tick and script_observer_tick, as far as sprites go. The kit draws
// nothing in the second dispatch of a frame, as ui_kit_draw.luau.
struct Title {
    uint32_t frame = 100u;
    Sprites shown; // in this frame
    Sprites hud;   // what the scripts draw
    Sprites tick_sprites, saved;
    uint32_t last_tick = 0u, replayed = 0u, saved_in = 0u, kit_frame = 0u;
    bool every_frame = true; // game_tick = frame
    uint32_t missed = 0u;    // what the log calls missed simulation frames

    void next_frame()
    {
        ++frame;
        shown.clear();
    }

    void replay()
    {
        replayed = frame;
        shown.insert(shown.end(), saved.begin(), saved.end());
    }

    void observer()
    {
        if (!saved.empty() && frame != last_tick && frame != replayed) {
            ++missed;
            replay();
        }
    }

    void tick(bool dispatched)
    {
        tick_sprites.clear();
        if (dispatched && kit_frame != frame) {
            kit_frame = frame;
            for (int sprite : hud) {
                tick_sprites.push_back(sprite);
                if (replayed != frame)
                    shown.push_back(sprite);
            }
        }
        const HudTickEnd end =
            vise::port::end_hud_tick({frame, last_tick, replayed, saved_in, dispatched, !saved.empty()});
        if (vise::port::replay_is_missed_frame(end, every_frame))
            ++missed;
        switch (end) {
        case HudTickEnd::save:
            saved = tick_sprites;
            saved_in = frame;
            break;
        case HudTickEnd::replay:
            replay();
            break;
        case HudTickEnd::nothing:
            break;
        }
        last_tick = frame;
    }
};

std::string fixed_cadence_never_blinks()
{
    Title t;
    t.hud = {1, 2, 3};
    t.tick(true);
    CHECK(t.shown == t.hud);
    for (int i = 1; i < 40; ++i) {
        t.next_frame();
        t.tick(i % 4 == 0);
        CHECK(t.shown == t.hud);
        CHECK(t.saved == t.hud);
    }
    return {};
}

std::string only_missed_frames_are_counted()
{
    // 120 fps with game_tick = fixed at 30 Hz: three replays for each script tick, none of them a miss.
    Title fixed;
    fixed.every_frame = false;
    fixed.hud = {1, 2};
    fixed.tick(true);
    for (int i = 1; i < 600; ++i) {
        fixed.next_frame();
        fixed.tick(i % 4 == 0);
        CHECK(fixed.shown == fixed.hud);
    }
    CHECK(fixed.missed == 0u);
    // A frame without any tick of ours is one, whatever the cadence.
    fixed.next_frame();
    fixed.observer();
    CHECK(fixed.shown == fixed.hud);
    CHECK(fixed.missed == 1u);

    Title frame;
    frame.hud = {1, 2};
    frame.tick(true);
    frame.next_frame();
    frame.tick(true);
    CHECK(frame.missed == 0u);
    frame.next_frame();
    frame.tick(false);
    CHECK(frame.shown == frame.hud);
    CHECK(frame.missed == 1u);
    return {};
}

std::string closed_hud_is_gone()
{
    Title t;
    t.hud = {1, 2};
    t.tick(true);
    t.next_frame();
    t.hud = {};
    t.tick(false); // the scripts have not run since: still open
    CHECK((t.shown == Sprites{1, 2}));
    t.next_frame();
    t.tick(true);
    CHECK(t.shown.empty() && t.saved.empty());
    for (int i = 0; i < 4; ++i) {
        t.next_frame();
        t.observer();
        t.tick(false);
        CHECK(t.shown.empty());
    }
    return {};
}

std::string late_dispatch_counts()
{
    Title t;
    t.hud = {1};
    t.tick(true);
    // Two ticks a frame, of which only the second is ever due.
    for (int i = 2; i < 10; ++i) {
        t.next_frame();
        t.tick(false);
        const Sprites before = t.hud;
        t.hud = {i};
        t.tick(true);
        CHECK(t.shown == before);
        CHECK(t.saved == t.hud);
    }
    // And one that closes the HUD.
    t.next_frame();
    t.tick(false);
    t.hud = {};
    t.tick(true);
    t.next_frame();
    t.tick(false);
    CHECK(t.shown.empty());
    return {};
}

std::string second_dispatch_keeps_the_first()
{
    Title t;
    t.hud = {1, 2};
    t.tick(true);
    t.tick(true); // the kit draws nothing here
    CHECK(t.shown == t.hud && t.saved == t.hud);
    t.next_frame();
    t.observer();
    CHECK(t.shown == t.hud);
    return {};
}

std::string observer_replay_is_not_repeated()
{
    Title t;
    t.hud = {1, 2};
    t.tick(true);
    t.next_frame();
    t.observer();
    t.tick(false);
    CHECK(t.shown == t.hud);
    t.next_frame();
    t.tick(false);
    t.observer();
    CHECK(t.shown == t.hud);
    t.next_frame();
    t.observer();
    t.hud = {3};
    t.tick(true); // recorded, not drawn over the replay
    CHECK((t.shown == Sprites{1, 2}));
    CHECK(t.saved == t.hud);
    return {};
}

std::string observer_out_of_phase_never_blinks()
{
    // Out-of-phase loader_frame vs real_frame: two ticks land in real_frame 100 (loader_frame 50 and 51),
    // then real_frame advances to 101 while loader_frame stays 51 (no pengvin_vise_tick), then both advance.
    Title t;
    t.hud = {1, 2, 3};
    uint32_t loader_frame = 50u;
    uint32_t last_loader_frame = 49u;
    uint32_t obs_frame = 0u;
    uint32_t obs_other = 0u;

    auto observe = [&](bool elected, bool allow_other = true) {
        const auto res = vise::port::step_hud_observer(
            {t.frame, loader_frame, t.last_tick, last_loader_frame, t.replayed, elected, allow_other,
             !t.saved.empty()},
            obs_frame, obs_other);
        if (res.replay) {
            ++t.missed;
            t.replay();
        }
        return res;
    };

    // Frame 100, loader_frame 50: first tick draws and saves sprites.
    t.tick(true);
    last_loader_frame = loader_frame;
    CHECK(t.shown == t.hud && t.saved == t.hud);

    // Same simulation frame 100, loader_frame advances early to 51: kit skips, saved sprites stay intact.
    loader_frame = 51u;
    auto r = observe(true);
    CHECK(r.keep_unlatched && !r.replay);
    t.tick(true);
    last_loader_frame = loader_frame;
    CHECK(t.shown == t.hud && t.saved == t.hud);

    // Simulation frame 101 while loader_frame is still 51: observer replays on elected thread, no blink.
    t.next_frame();
    r = observe(true);
    CHECK(r.keep_unlatched && r.replay);
    CHECK(t.shown == t.hud);
    CHECK(t.missed == 1u);

    // Repeat visit in frame 101 must not replay a second time.
    r = observe(true);
    CHECK(r.keep_unlatched && !r.replay);
    CHECK(t.shown == t.hud);

    // Simulation frame 102 with loader_frame still 51 and elected thread skipped: 4th other thread replays.
    t.next_frame();
    for (int i = 0; i < 3; ++i) {
        r = observe(false);
        CHECK(r.keep_unlatched && !r.replay);
        CHECK(t.shown.empty());
    }
    r = observe(false);
    CHECK(r.keep_unlatched && r.replay);
    CHECK(t.shown == t.hud);
    CHECK(t.missed == 2u);

    // Fallback replay followed by an elected tick in the same frame records new sprites without double-drawing.
    loader_frame = 52u;
    t.hud = {4, 5};
    r = observe(true);
    CHECK(r.keep_unlatched && !r.replay);
    t.tick(true);
    last_loader_frame = loader_frame;
    CHECK((t.shown == Sprites{1, 2, 3}));
    CHECK((t.saved == Sprites{4, 5}));

    // Simulation frame 103, loader_frame advances to 53: elected observer defers to the imminent tick.
    t.next_frame();
    loader_frame = 53u;
    r = observe(true);
    CHECK(r.keep_unlatched && !r.replay);
    t.tick(true);
    last_loader_frame = loader_frame;
    CHECK((t.shown == Sprites{4, 5}));

    // Pre-0.3.2 host (allow_other_threads == false): non-elected threads never replay, elected thread still does.
    t.next_frame();
    for (int i = 0; i < 6; ++i) {
        r = observe(false, false);
        CHECK(r.keep_unlatched && !r.replay);
        CHECK(t.shown.empty());
    }
    r = observe(true, false);
    CHECK(r.keep_unlatched && r.replay);
    CHECK((t.shown == Sprites{4, 5}));

    // Closing the HUD lets the observer re-latch (keep_unlatched == false).
    t.next_frame();
    loader_frame = 54u;
    t.hud = {};
    t.tick(true);
    last_loader_frame = loader_frame;
    CHECK(t.saved.empty());
    t.next_frame();
    r = observe(true);
    CHECK(!r.keep_unlatched && !r.replay);
    return {};
}

std::string observer_respects_gap_and_wraparound()
{
    uint32_t obs_frame = 0u;
    uint32_t obs_other = 0u;
    // Exact gap boundary: gap == kMaxHudReplayGap (6) replays, gap == 7 does not.
    auto r = vise::port::step_hud_observer({196u, 50u, 190u, 50u, 0u, true, true, true}, obs_frame, obs_other);
    CHECK(r.keep_unlatched && r.replay);
    r = vise::port::step_hud_observer({197u, 50u, 190u, 50u, 0u, true, true, true}, obs_frame, obs_other);
    CHECK(r.keep_unlatched && !r.replay);

    // Backwards counter reset (e.g. reload) gives a huge unsigned gap and must not replay.
    r = vise::port::step_hud_observer({50u, 50u, 100u, 50u, 0u, true, true, true}, obs_frame, obs_other);
    CHECK(r.keep_unlatched && !r.replay);

    // Unsigned 32-bit wraparound across 0xFFFFFFFF -> 0x00000001 (gap = 2 <= 6): still replays.
    r = vise::port::step_hud_observer({1u, 50u, 0xFFFFFFFFu, 50u, 0u, true, true, true}, obs_frame, obs_other);
    CHECK(r.keep_unlatched && r.replay);
    return {};
}

thread_local std::string g_failure;

} // namespace

extern "C" const char* vise_hud_replay_test(const char* name)
{
    using Case = std::string (*)();
    static const std::pair<const char*, Case> cases[] = {
        {"fixed_cadence_never_blinks", &fixed_cadence_never_blinks},
        {"only_missed_frames_are_counted", &only_missed_frames_are_counted},
        {"closed_hud_is_gone", &closed_hud_is_gone},
        {"late_dispatch_counts", &late_dispatch_counts},
        {"second_dispatch_keeps_the_first", &second_dispatch_keeps_the_first},
        {"observer_replay_is_not_repeated", &observer_replay_is_not_repeated},
        {"observer_out_of_phase_never_blinks", &observer_out_of_phase_never_blinks},
        {"observer_respects_gap_and_wraparound", &observer_respects_gap_and_wraparound},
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
