#pragma once

#include <algorithm>

namespace vise_menu {

// Deadlines are relative to one spawn. A slow frame must never replay missed polls.
struct VehicleSpawnTiming {
    double next_poll = 0.1;
    double next_stream_request = 1.0;
    double retry_interval = 0.1;
    double seat_deadline = 0.0;

    bool poll(double elapsed) noexcept {
        if (elapsed < next_poll) return false;
        next_poll = elapsed + 0.1;
        return true;
    }

    bool refresh_model(double elapsed) noexcept {
        if (elapsed < next_stream_request) return false;
        next_stream_request = elapsed + 1.0;
        return true;
    }

    void back_off(double elapsed) noexcept {
        retry_interval = std::min(0.5, retry_interval * 2.0);
        next_poll = elapsed + retry_interval;
    }

    void submitted(double elapsed) noexcept {
        retry_interval = 0.1;
        next_poll = elapsed + 0.15;
    }

    void seating(double elapsed) noexcept {
        seat_deadline = elapsed + 2.0;
        next_poll = elapsed + 0.1;
    }
};

} // namespace vise_menu
