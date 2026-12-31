#pragma once

#include "menu_ui.hpp"
#if defined(_WIN32) && !defined(PENGVIN_NATIVE)
#include "overlay_d3d11.hpp"
#include "overlay_dx12.hpp"
#else
// PengVIn: the menu draws through PengVIn's overlay surface (vise/port).
#include "vise_menu_overlay_pengvin.hpp"
#include <vise.h>
#endif

#include <atomic>
#include <functional>

namespace vise_menu {

#if defined(_WIN32) && !defined(PENGVIN_NATIVE)
// Picks the renderer for the runner it finds itself in:
//   * Wine / Proton on a D3D12-only runner: the DX12 overlay (a layered D3D11
//     window plus a flip-model swap chain is not possible under DXVK, so the
//     D3D11 overlay draws nothing there).
//   * ReShade present on Windows: the in-process DX12 overlay, so VISE Menu
//     never spins up a separate D3D11 device/swapchain/HWND for ReShade's
//     dxgi/d3d11 proxy to intercept or occlude.
//   * Native Windows (no ReShade): the trusted D3D11 overlay, as before.
//   * VISE_MENU_OVERLAY=dx12 or d3d11 overrides the automatic choice.
// Each is the other's fallback if it fails to start.
class MenuOverlay {
public:
    MenuOverlay() = default;
    ~MenuOverlay() { stop(); }

    bool start(MenuUi* ui,
               std::function<HudState()> hud_provider,
               std::function<void()> on_quick_waypoint = {},
               std::function<void()> on_worker_exit = {},
               const vise_host_api_v1* host = nullptr);
    void stop();

    [[nodiscard]] bool is_running() const noexcept {
        return using_dx12() ? dx12_.is_running() : d3d11_.is_running();
    }
    [[nodiscard]] bool dx12_install_pending() const noexcept { return dx12_.install_pending(); }
    [[nodiscard]] const char* backend() const noexcept {
        return using_dx12() ? "DX12" : "D3D11";
    }
    [[nodiscard]] const char* backend_reason() const noexcept {
        return dx12_fallback_.load(std::memory_order_acquire) ? "DX12 fallback" : backend_reason_;
    }

private:
    [[nodiscard]] bool using_dx12() const noexcept {
        return using_dx12_ && !dx12_fallback_.load(std::memory_order_acquire);
    }

    OverlayDx12 dx12_;
    OverlayD3D11 d3d11_;
    std::atomic<bool> dx12_fallback_{false};
    const char* backend_reason_ = nullptr;
    bool using_dx12_ = false;
    bool started_ = false;
};
#else
// PengVIn: one renderer, PengVIn's overlay surface.
class MenuOverlay {
public:
    MenuOverlay() = default;
    ~MenuOverlay() { stop(); }

    bool start(MenuUi* ui,
               std::function<HudState()> hud_provider,
               std::function<void()> on_quick_waypoint = {},
               std::function<void()> on_worker_exit = {},
               const vise_host_api_v1* host = nullptr) {
        (void)host;
        return pengvin_.start(ui, std::move(hud_provider), std::move(on_quick_waypoint), std::move(on_worker_exit));
    }
    void stop() { pengvin_.stop(); }

    [[nodiscard]] bool is_running() const noexcept { return pengvin_.is_running(); }
    [[nodiscard]] bool dx12_install_pending() const noexcept { return false; }
    [[nodiscard]] const char* backend() const noexcept { return "PengVIn"; }
    [[nodiscard]] const char* backend_reason() const noexcept { return nullptr; }

private:
    OverlayPengvin pengvin_;
};
#endif

} // namespace vise_menu
