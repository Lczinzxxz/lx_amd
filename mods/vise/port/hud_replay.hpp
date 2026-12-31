#pragma once

// PengVIn port: what becomes of the recorded HUD sprites when a tick ends. The title shows a script sprite for
// one simulation frame, so a frame in which no script draws needs the last drawn set again.

#include <cstddef>
#include <cstdint>

namespace vise::port {

// The title's list holds this many script sprites a frame.
inline constexpr std::size_t kMaxHudSprites = 400u;

struct HudTick {
    uint32_t real_frame = 0u;      // the title's simulation frame
    uint32_t last_tick_frame = 0u; // that of the tick before
    uint32_t replayed_frame = 0u;  // the last one the saved set was drawn in again, 0 for none
    uint32_t saved_frame = 0u;     // the one the saved set was recorded in, 0 for none
    bool dispatched = false;      // scripts ran in this tick
    bool have_saved = false;
};

enum class HudTickEnd {
    nothing,
    save,   // what this tick recorded, even when that is nothing, is the set to draw again
    replay, // draw the saved set in this frame
};

// Scripts draw in the first tick that runs them in a simulation frame; the kit draws nothing in a second one.
// That first tick's set counts, empty or not: an empty one means the UI closed. With game_tick = fixed it need
// not be the frame's first tick, and a frame whose first tick runs no scripts gets the saved set at once. Scripts
// that run later in such a frame are recorded but not drawn (invoke_direct_title_native), so nothing is drawn
// twice.
inline HudTickEnd end_hud_tick(const HudTick& t) noexcept
{
    const bool new_frame = t.real_frame != t.last_tick_frame;
    if (t.dispatched)
        return new_frame || t.real_frame != t.saved_frame ? HudTickEnd::save : HudTickEnd::nothing;
    if (new_frame && t.real_frame != t.replayed_frame && t.have_saved)
        return HudTickEnd::replay;
    return HudTickEnd::nothing;
}

// Whether a replay at the end of a tick made up for a simulation frame the scripts should have drawn in. With
// game_tick = fixed most frames have no script tick, so there it is routine.
inline bool replay_is_missed_frame(HudTickEnd end, bool every_frame) noexcept
{
    return end == HudTickEnd::replay && every_frame;
}

// Max simulation-frame gap across which saved HUD sprites are still replayed (guards against stale
// sprites across loading screens or long pauses).
inline constexpr uint32_t kMaxHudReplayGap = 6u;
inline constexpr uint32_t kHudObserverOtherThreshold = 4u;

struct HudObserverInput {
    uint32_t real_frame = 0u;        // the title's simulation frame (MISC::GET_FRAME_COUNT)
    uint32_t loader_frame = 0u;      // PengVIn's script-hook FRAME_NUMBER
    uint32_t last_tick_frame = 0u;   // real_frame of the last pengvin_vise_tick
    uint32_t last_loader_frame = 0u; // loader_frame of the last pengvin_vise_tick
    uint32_t replayed_frame = 0u;    // real_frame of the last HUD replay, 0 for none
    bool is_elected_thread = false;
    bool allow_other_threads = true; // false on hosts before ABI 1.8 (0.3.2) without engine-job filtering
    bool have_saved = false;
};

struct HudObserverResult {
    bool keep_unlatched = false; // returned to PengVIn's script observer
    bool replay = false;         // draw the saved sprites now for real_frame
};

// Decides whether a script-observer visit should keep PengVIn's script hook unlatched and whether it should
// replay the saved HUD sprites for a new simulation frame whose loader_frame has not triggered a tick.
inline HudObserverResult step_hud_observer(const HudObserverInput& in, uint32_t& obs_real_frame,
                                           uint32_t& obs_other_threads) noexcept
{
    if (!in.have_saved)
        return {false, false};
    const uint32_t gap = in.real_frame - in.last_tick_frame;
    if (in.last_tick_frame == 0u || in.real_frame == in.last_tick_frame ||
        in.real_frame == in.replayed_frame || gap > kMaxHudReplayGap) {
        // Keep unlatched while HUD sprites exist so we observe every simulation frame even when
        // pengvin-loader's FRAME_NUMBER has not advanced yet.
        return {true, false};
    }
    if (in.real_frame != obs_real_frame) {
        obs_real_frame = in.real_frame;
        obs_other_threads = 0u;
    }
    const bool tick_will_run_now = in.is_elected_thread && in.loader_frame != in.last_loader_frame;
    if (tick_will_run_now)
        return {true, false};
    if (in.is_elected_thread)
        return {true, true};
    if (!in.allow_other_threads)
        return {true, false};
    ++obs_other_threads;
    return {true, obs_other_threads >= kHudObserverOtherThreshold};
}

} // namespace vise::port
