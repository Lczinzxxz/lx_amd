#pragma once

#include <vise.h>

#include <array>
#include <cstddef>
#include <cstdint>
#include <mutex>
#include <string>
#include <string_view>

namespace vise::core {

// Thread-safe bounded history of host log lines, read through the ABI 1.7
// read_log host function. The host appends every line it writes to vise.log.
class LogHistory {
public:
    static constexpr std::size_t capacity = VISE_LOG_HISTORY_LINES;
    static constexpr std::size_t max_line_bytes = VISE_LOG_HISTORY_LINE_BYTES;

    LogHistory() = default;
    LogHistory(const LogHistory&) = delete;
    LogHistory& operator=(const LogHistory&) = delete;

    // Stores a message, one entry per line (split at '\n', '\r' before it dropped,
    // each line cut to max_line_bytes), and returns the sequence of its last line
    // (0 if it could not be stored).
    uint64_t append(vise_log_level_t level, std::string_view message) noexcept;

    // Delivers lines newer than after_sequence, oldest first, outside the lock.
    // Returns the sequence of the last line delivered, or after_sequence.
    uint64_t read(uint64_t after_sequence, vise_log_line_fn fn, void* user) const noexcept;

    uint64_t last_sequence() const noexcept;

private:
    struct Line {
        uint64_t sequence = 0;
        vise_log_level_t level = VISE_LOG_INFO;
        std::string text;
    };

    mutable std::mutex mutex_;
    std::array<Line, capacity> lines_{};
    uint64_t last_sequence_ = 0;
};

} // namespace vise::core
