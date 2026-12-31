#pragma once

// PengVIn port: script tick pacing. Windows drives Core::dispatch from its script-thread hook through
// vise::core::ScriptTickScheduler (core_dll.cpp); PengVIn calls the mod's tick once per game frame on the
// script thread, so the same scheduler decides here whether that frame gets a tick and with which dt.

#include <vise/core_config.hpp>
#include <vise/script_tick_scheduler.hpp>

#include <algorithm>
#include <chrono>
#include <cstdint>

namespace vise::port {

// As core_dll.cpp sets up its scheduler: interval 1/tick_hz, every_frame for game_tick = frame.
inline void reset_script_tick(vise::core::ScriptTickScheduler& scheduler, vise::core::GameTick mode,
                              uint32_t tick_hz) noexcept
{
    const uint32_t safe_tick_hz = std::max<uint32_t>(tick_hz, 1u);
    scheduler.reset(std::chrono::duration_cast<vise::core::ScriptTickScheduler::Duration>(
        std::chrono::duration<double>(1.0 / static_cast<double>(safe_tick_hz))));
    scheduler.every_frame = (mode == vise::core::GameTick::frame);
}

// One game frame. Returns the dt to dispatch (real time since the last tick, clamped to [0.001, 0.25] by
// commit_dispatch), or a negative value when this frame gets no tick (game_tick = fixed, not yet due).
inline double next_script_tick(vise::core::ScriptTickScheduler& scheduler,
                               vise::core::ScriptTickScheduler::TimePoint now) noexcept
{
    if (!scheduler.every_frame && !scheduler.is_due(now))
        return -1.0;
    return scheduler.commit_dispatch(now);
}

} // namespace vise::port
