#pragma once

#include <algorithm>
#include <array>
#include <cmath>
#include <cstddef>
#include <cstdint>
#include <cstdio>
#include <mutex>
#include <string>

namespace vise_menu {

inline constexpr double kDefaultFrameBudgetMs = 16.6666667; // 60 Hz frame budget
inline constexpr double kBudgetWarnThresholdMs = 2.0;
inline constexpr double kBudgetHotThresholdMs  = 5.0;

enum class FrameBudgetGrade : int {
    Healthy  = 0,
    Moderate = 1,
    Heavy    = 2,
};

[[nodiscard]] inline double sanitize_perf_ms(double ms) noexcept {
    if (!std::isfinite(ms) || ms < 0.0) {
        return 0.0;
    }
    return std::min(ms, 60000.0);
}

[[nodiscard]] inline double frame_budget_percent(double elapsed_ms,
                                                 double budget_ms = kDefaultFrameBudgetMs) noexcept {
    const double safe_ms = sanitize_perf_ms(elapsed_ms);
    const double safe_budget = (std::isfinite(budget_ms) && budget_ms > 0.001)
        ? budget_ms
        : kDefaultFrameBudgetMs;
    return std::clamp((safe_ms / safe_budget) * 100.0, 0.0, 999.0);
}

[[nodiscard]] inline FrameBudgetGrade classify_frame_budget(double elapsed_ms) noexcept {
    const double safe_ms = sanitize_perf_ms(elapsed_ms);
    if (safe_ms >= kBudgetHotThresholdMs) {
        return FrameBudgetGrade::Heavy;
    }
    if (safe_ms >= kBudgetWarnThresholdMs) {
        return FrameBudgetGrade::Moderate;
    }
    return FrameBudgetGrade::Healthy;
}

[[nodiscard]] inline const char* frame_budget_label(FrameBudgetGrade grade) noexcept {
    switch (grade) {
        case FrameBudgetGrade::Moderate: return "WARN";
        case FrameBudgetGrade::Heavy:    return "HOT";
        case FrameBudgetGrade::Healthy:
        default:                         return "OK";
    }
}

[[nodiscard]] inline std::string format_budget_bar(double elapsed_ms,
                                                   double budget_ms = kDefaultFrameBudgetMs,
                                                   std::size_t width = 10u) {
    const std::size_t safe_w = std::clamp<std::size_t>(width, 4u, 24u);
    const double pct = frame_budget_percent(elapsed_ms, budget_ms);
    const double clamped_ratio = std::clamp(pct / 100.0, 0.0, 1.0);
    const std::size_t filled = static_cast<std::size_t>(
        std::lround(clamped_ratio * static_cast<double>(safe_w)));

    std::string bar;
    bar.reserve(safe_w + 18u);
    bar.push_back('[');
    for (std::size_t i = 0u; i < safe_w; ++i) {
        bar.push_back(i < filled ? '#' : '.');
    }
    bar.push_back(']');

    char tail[32]{};
    std::snprintf(tail, sizeof(tail), " %.0f%% %s",
                  pct, frame_budget_label(classify_frame_budget(elapsed_ms)));
    bar += tail;
    return bar;
}

// Rolling ring-buffer + peak timing accumulator (pure portable C++20).
struct RollingPerfStats {
    static constexpr std::size_t kWindowSize = 64u;

    std::uint64_t samples = 0u;
    double last_ms = 0.0;
    double avg_ms = 0.0;
    double max_ms = 0.0;
    double total_ms = 0.0;

    std::array<double, kWindowSize> window{};
    std::size_t window_count = 0u;
    std::size_t window_head = 0u;
    double window_sum = 0.0;

    void record(double elapsed_ms) noexcept {
        const double ms = sanitize_perf_ms(elapsed_ms);
        ++samples;
        last_ms = ms;
        total_ms += ms;
        if (ms > max_ms) {
            max_ms = ms;
        }

        if (window_count < kWindowSize) {
            window[window_count] = ms;
            ++window_count;
            window_sum += ms;
        } else {
            window_sum -= window[window_head];
            window[window_head] = ms;
            window_sum += ms;
            window_head = (window_head + 1u) % kWindowSize;
            if (window_head == 0u) {
                // Periodically recompute exact sum to avoid floating-point drift.
                double exact = 0.0;
                for (double v : window) {
                    exact += v;
                }
                window_sum = exact;
            }
        }
        avg_ms = (window_count > 0u) ? (window_sum / static_cast<double>(window_count)) : 0.0;
    }

    void reset_peaks() noexcept {
        max_ms = (samples > 0u) ? last_ms : 0.0;
    }

    void reset_all() noexcept {
        samples = 0u;
        last_ms = 0.0;
        avg_ms = 0.0;
        max_ms = 0.0;
        total_ms = 0.0;
        window.fill(0.0);
        window_count = 0u;
        window_head = 0u;
        window_sum = 0.0;
    }
};

enum class PerfSection : std::size_t {
    TotalTick        = 0u,
    ActionQueue      = 1u,
    SelfAndCamera    = 2u,
    VehicleAndWeapon = 3u,
    WorldAndPop      = 4u,
    MissionsAnimsHud = 5u,
    ExtensionsBridge = 6u,
    Count            = 7u,
};

[[nodiscard]] inline const char* perf_section_name(PerfSection section) noexcept {
    switch (section) {
        case PerfSection::TotalTick:        return "Trainer Total Tick";
        case PerfSection::ActionQueue:      return "Action Queue & Hotkeys";
        case PerfSection::SelfAndCamera:    return "Self, Noclip & Free-Cam";
        case PerfSection::VehicleAndWeapon: return "Vehicle & Weapon Tick";
        case PerfSection::WorldAndPop:      return "World, Traffic & Carry";
        case PerfSection::MissionsAnimsHud: return "Missions, Anims & HUD";
        case PerfSection::ExtensionsBridge: return "Extensions / Luau Bridge";
        case PerfSection::Count:
        default:                            return "Unknown";
    }
}

[[nodiscard]] inline const char* perf_section_json_key(PerfSection section) noexcept {
    switch (section) {
        case PerfSection::TotalTick:        return "total";
        case PerfSection::ActionQueue:      return "action_queue";
        case PerfSection::SelfAndCamera:    return "self_camera";
        case PerfSection::VehicleAndWeapon: return "vehicle_weapon";
        case PerfSection::WorldAndPop:      return "world_pop";
        case PerfSection::MissionsAnimsHud: return "missions_anims_hud";
        case PerfSection::ExtensionsBridge: return "extensions_bridge";
        case PerfSection::Count:
        default:                            return "unknown";
    }
}

struct PerfSectionSnapshot {
    const char* name = "";
    std::uint64_t samples = 0u;
    double last_ms = 0.0;
    double avg_ms = 0.0;
    double max_ms = 0.0;
};

struct PerfProfilerSnapshot {
    std::uint64_t total_ticks = 0u;
    double tick_hz = 0.0;
    double game_fps = 0.0;
    double dt_avg_ms = 0.0;
    std::array<PerfSectionSnapshot, static_cast<std::size_t>(PerfSection::Count)> sections{};

    [[nodiscard]] const PerfSectionSnapshot& total() const noexcept {
        return sections[static_cast<std::size_t>(PerfSection::TotalTick)];
    }
};

// Sliding-window FPS estimator over monotonic wall-clock samples (pure portable C++20).
struct GameFpsWindow {
    static constexpr std::size_t kCapacity = 64u;
    static constexpr double kWindowSec = 0.50;
    static constexpr double kMinSpanSec = 0.05;

    struct Sample {
        double time_sec = 0.0;
        std::uint32_t counter = 0u;
    };

    std::array<Sample, kCapacity> ring{};
    std::size_t head = 0u;
    std::size_t count = 0u;
    double current_fps = 0.0;
    bool has_advance = false;

    void reset() noexcept {
        head = 0u;
        count = 0u;
        current_fps = 0.0;
        has_advance = false;
    }

    void record(std::uint32_t counter, double now_sec) noexcept {
        if (!std::isfinite(now_sec)) {
            return;
        }
        if (count == 0u) {
            ring[0] = Sample{now_sec, counter};
            head = 0u;
            count = 1u;
            return;
        }
        const Sample& newest = ring[(head + count - 1u) % kCapacity];
        if (now_sec < newest.time_sec) {
            reset();
            ring[0] = Sample{now_sec, counter};
            count = 1u;
            return;
        }
        const std::uint32_t delta = counter - newest.counter;
        if (delta == 0u) {
            return;
        }
        if (delta > 100000u) {
            reset();
            ring[0] = Sample{now_sec, counter};
            count = 1u;
            return;
        }
        has_advance = true;
        if (count < kCapacity) {
            ring[(head + count) % kCapacity] = Sample{now_sec, counter};
            ++count;
        } else {
            ring[head] = Sample{now_sec, counter};
            head = (head + 1u) % kCapacity;
        }
        while (count > 2u) {
            const Sample& next_oldest = ring[(head + 1u) % kCapacity];
            if ((now_sec - next_oldest.time_sec) >= kWindowSec) {
                head = (head + 1u) % kCapacity;
                --count;
            } else {
                break;
            }
        }
        const Sample& oldest = ring[head];
        const Sample& latest = ring[(head + count - 1u) % kCapacity];
        const double span_sec = latest.time_sec - oldest.time_sec;
        const std::uint32_t span_frames = latest.counter - oldest.counter;
        if (span_sec >= kMinSpanSec && span_frames > 0u) {
            current_fps = std::clamp(static_cast<double>(span_frames) / span_sec, 0.0, 999.0);
        }
    }
};

class TrainerPerfProfiler {
public:
    void record_section(PerfSection section, double elapsed_ms) noexcept {
        const std::size_t idx = static_cast<std::size_t>(section);
        if (idx >= static_cast<std::size_t>(PerfSection::Count)) {
            return;
        }
        std::lock_guard<std::mutex> lk(mutex_);
        sections_[idx].record(elapsed_ms);
    }

    void record_tick_interval(double dt_seconds) noexcept {
        if (!std::isfinite(dt_seconds) || dt_seconds <= 0.0) {
            return;
        }
        const double clamped_ms = std::clamp(dt_seconds * 1000.0, 0.25, 1000.0);
        std::lock_guard<std::mutex> lk(mutex_);
        dt_stats_.record(clamped_ms);
    }

    void record_game_frame(std::uint32_t frame_count, double now_sec) noexcept {
        std::lock_guard<std::mutex> lk(mutex_);
        frame_fps_.record(frame_count, now_sec);
    }

    // Last rendered frame duration (MISC::GET_FRAME_TIME, seconds). This is the
    // render rate. A script-tick counter that never advances must not replace it.
    void record_render_frame_dt(float frame_dt_sec, double now_sec) noexcept {
        if (!std::isfinite(frame_dt_sec) || frame_dt_sec < 1.0e-4f || frame_dt_sec > 0.5f ||
            !std::isfinite(now_sec)) {
            return;
        }
        const double instant = std::clamp(1.0 / static_cast<double>(frame_dt_sec), 0.0, 999.0);
        std::lock_guard<std::mutex> lk(mutex_);
        if (!render_fps_valid_ || !std::isfinite(render_fps_stamp_sec_) || now_sec < render_fps_stamp_sec_) {
            render_fps_ = instant;
            render_fps_valid_ = true;
            render_fps_stamp_sec_ = now_sec;
            return;
        }
        const double age = now_sec - render_fps_stamp_sec_;
        render_fps_stamp_sec_ = now_sec;
        const double alpha = 1.0 - std::exp(-age / 0.25);
        render_fps_ += (instant - render_fps_) * std::clamp(alpha, 0.0, 1.0);
        render_fps_ = std::clamp(render_fps_, 0.0, 999.0);
    }

    void record_tick_wall_time(double now_sec) noexcept {
        std::lock_guard<std::mutex> lk(mutex_);
        ++tick_wall_seq_;
        tick_wall_fps_.record(tick_wall_seq_, now_sec);
    }

    void reset_peaks() noexcept {
        std::lock_guard<std::mutex> lk(mutex_);
        for (auto& s : sections_) {
            s.reset_peaks();
        }
        dt_stats_.reset_peaks();
    }

    void reset_all() noexcept {
        std::lock_guard<std::mutex> lk(mutex_);
        for (auto& s : sections_) {
            s.reset_all();
        }
        dt_stats_.reset_all();
        frame_fps_.reset();
        tick_wall_fps_.reset();
        tick_wall_seq_ = 0u;
        render_fps_ = 0.0;
        render_fps_stamp_sec_ = 0.0;
        render_fps_valid_ = false;
    }

    [[nodiscard]] PerfProfilerSnapshot snapshot() const {
        std::lock_guard<std::mutex> lk(mutex_);
        PerfProfilerSnapshot out{};
        out.total_ticks = sections_[static_cast<std::size_t>(PerfSection::TotalTick)].samples;
        out.dt_avg_ms = dt_stats_.avg_ms;
        out.tick_hz = (dt_stats_.avg_ms > 0.01) ? std::clamp(1000.0 / dt_stats_.avg_ms, 0.0, 1000.0) : 0.0;
        if (render_fps_valid_ && render_fps_ > 0.0) {
            out.game_fps = render_fps_;
        } else if (frame_fps_.has_advance && frame_fps_.current_fps > 0.0) {
            out.game_fps = frame_fps_.current_fps;
        } else if (tick_wall_fps_.has_advance && tick_wall_fps_.current_fps > 0.0) {
            out.game_fps = tick_wall_fps_.current_fps;
        } else {
            out.game_fps = out.tick_hz;
        }
        for (std::size_t i = 0u; i < static_cast<std::size_t>(PerfSection::Count); ++i) {
            const auto& st = sections_[i];
            out.sections[i] = PerfSectionSnapshot{
                perf_section_name(static_cast<PerfSection>(i)),
                st.samples,
                st.last_ms,
                st.avg_ms,
                st.max_ms,
            };
        }
        return out;
    }

private:
    mutable std::mutex mutex_;
    std::array<RollingPerfStats, static_cast<std::size_t>(PerfSection::Count)> sections_{};
    RollingPerfStats dt_stats_{};
    GameFpsWindow frame_fps_{};
    GameFpsWindow tick_wall_fps_{};
    std::uint32_t tick_wall_seq_ = 0u;
    double render_fps_ = 0.0;
    double render_fps_stamp_sec_ = 0.0;
    bool render_fps_valid_ = false;
};

} // namespace vise_menu
