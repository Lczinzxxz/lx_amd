#pragma once

#include <atomic>
#include <thread>

namespace vise::core {

// Built-in opt-in QoL worker (vise.ini: hide_cursor = true, auto_skip_intro = true):
// 1. Hides the OS cursor over the game client area while any controller
//    (XInput, SDL3, or WinMM HID) is active; restores immediately on KBM input.
// 2. Auto-skips the flat startup title screen in the foreground or background
//    across all controller types and keyboard.
class QolWorker {
public:
    using LogFn = void (*)(void* user, const char* msg) noexcept;

    QolWorker() = default;
    ~QolWorker() { stop(); }

    QolWorker(const QolWorker&) = delete;
    QolWorker& operator=(const QolWorker&) = delete;

    void start(bool hide_cursor, bool auto_skip_intro, LogFn log_fn = nullptr, void* log_user = nullptr);
    void set_hide_cursor(bool enabled) noexcept;
    void notify_gameplay_started() noexcept;
    void stop() noexcept;

private:
#ifdef _WIN32
    std::atomic<bool> stop_flag_{false};
    std::atomic<bool> gameplay_started_{false};
    std::atomic<bool> hide_cursor_{false};
    bool auto_skip_intro_ = false;
    LogFn log_fn_ = nullptr;
    void* log_user_ = nullptr;
    std::thread thread_;
#endif
};

} // namespace vise::core
