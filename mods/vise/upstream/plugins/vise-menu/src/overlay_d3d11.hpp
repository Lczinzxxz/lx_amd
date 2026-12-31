#pragma once

#include "menu_ui.hpp"

#include <vise.h>

#include <atomic>
#include <cstdint>
#include <functional>
#include <thread>

namespace vise_menu {

// Dedicated-thread transparent, click-through, non-activating D3D11 overlay.
// Tracks the game process's primary window and renders MenuUi via ImDrawList
// without hooking the game's swapchain or stealing window focus.
class OverlayD3D11 {
public:
    OverlayD3D11();
    ~OverlayD3D11();

    OverlayD3D11(const OverlayD3D11&) = delete;
    OverlayD3D11& operator=(const OverlayD3D11&) = delete;
    OverlayD3D11(OverlayD3D11&&) = delete;
    OverlayD3D11& operator=(OverlayD3D11&&) = delete;

    // `on_quick_waypoint` is retained for call-site compatibility; waypoint teleport
    // quick-hotkey binding is opt-in (default Off) and polled on the Trainer script thread.
    // `on_worker_exit` runs on the overlay thread each time the worker ends, whatever
    // ended it (stop() or a failed start-up), after the worker has released input.
    // The overlay HWND can be recreated while the worker stays alive.
    bool start(MenuUi* ui,
               std::function<HudState()> hud_provider,
               std::function<void()> on_quick_waypoint = {},
               std::function<void()> on_worker_exit = {},
               const vise_host_api_v1* host = nullptr);
    void stop();

    [[nodiscard]] bool is_running() const noexcept { return running_.load(std::memory_order_acquire); }

private:
    void thread_main();

    MenuUi* ui_ = nullptr;
    std::function<HudState()> hud_provider_;
    std::function<void()> on_quick_waypoint_;
    std::function<void()> on_worker_exit_;
    const vise_host_api_v1* host_ = nullptr;

    std::atomic<bool> running_{false};
    std::atomic<bool> stop_requested_{false};
    std::atomic<std::uintptr_t> overlay_hwnd_{0};
    std::thread worker_;
};

} // namespace vise_menu
