#pragma once

#include <chrono>
#include <condition_variable>
#include <cstddef>
#include <cstdint>
#include <filesystem>
#include <fstream>
#include <mutex>
#include <string>
#include <string_view>
#include <thread>
#include <vector>

namespace vise::core {

// Writes vise.log on a thread of its own. A caller only appends its line to a
// buffer under a short lock, so a game thread that logs never waits for the
// file. The writer wakes for every line and flushes after each batch, so lines
// reach the file within moments. An urgent line (errors) is on the file before
// write_line returns, so it survives the game dying straight after it.
class LogWriter {
public:
    // A log storm past this many unwritten bytes waits for the writer (up to
    // max_wait) instead of growing the buffer without end.
    static constexpr std::size_t max_pending_bytes = std::size_t{1} << 20;
    // The longest a caller waits: for an urgent line, a flush, or a full buffer.
    // Bounded, so a writer that cannot run (a stalled disk) never hangs the game.
    static constexpr std::chrono::milliseconds max_wait{250};

    LogWriter() = default;
    ~LogWriter();
    LogWriter(const LogWriter&) = delete;
    LogWriter& operator=(const LogWriter&) = delete;

    // Truncates the file and starts the writer. Closes an earlier file first.
    bool open(const std::filesystem::path& path);
    // Tries each candidate path in order (creating parent directories for
    // fallback entries after index 0) until one opens. Returns false if none
    // could be opened; the writer stays closed and drops file writes safely.
    bool open_with_fallbacks(const std::vector<std::filesystem::path>& candidates,
                             std::filesystem::path* opened_path = nullptr);
    // Writes every queued line, then stops the writer and closes the file.
    // Lines given after close starts are dropped, as before open.
    void close() noexcept;
    bool is_open() const noexcept;

    // Queues "[label] message\n".
    void write_line(std::string_view label, std::string_view message, bool urgent) noexcept;
    // Waits (up to max_wait) until every line queued so far is on the file.
    bool flush() noexcept;

    uint64_t lines_queued() const noexcept;
    uint64_t lines_written() const noexcept;

private:
    void run() noexcept;
    // Caller holds lock; waits until line `seq` is written, the writer stops,
    // or max_wait passes.
    bool wait_written(std::unique_lock<std::mutex>& lock, uint64_t seq) noexcept;

    mutable std::mutex mutex_;
    std::condition_variable wake_;    // the writer waits here for lines or stop
    std::condition_variable landed_;  // callers wait here for a batch to land
    std::string pending_;
    uint64_t queued_ = 0;  // lines given to write_line since open
    uint64_t written_ = 0; // of those, lines on the file
    bool open_ = false;    // accepting lines
    bool running_ = false; // writer thread alive
    std::ofstream stream_; // only the writer thread touches it while running_
    std::thread thread_;
};

} // namespace vise::core
