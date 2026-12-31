#include "menu_overlay.hpp"

#include <vise.hpp>

#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#ifndef NOMINMAX
#define NOMINMAX
#endif
#include <windows.h>

#include <cstring>
#include <filesystem>
#include <utility>

namespace vise_menu {
namespace {

bool running_under_wine() noexcept {
    HMODULE ntdll = GetModuleHandleW(L"ntdll.dll");
    return ntdll != nullptr && GetProcAddress(ntdll, "wine_get_version") != nullptr;
}

bool module_exports_reshade(HMODULE mod) noexcept {
    if (!mod) {
        return false;
    }
    return GetProcAddress(mod, "ReShadeRegisterAddon") != nullptr ||
           GetProcAddress(mod, "ReShadeRegisterEvent") != nullptr ||
           GetProcAddress(mod, "ReShadeLogMessage") != nullptr;
}

bool detect_reshade() noexcept {
    constexpr const wchar_t* kDirectModules[] = {
        L"ReShade64.dll",
        L"ReShade.dll",
        L"ReShade64_Addon.dll",
    };
    for (const wchar_t* name : kDirectModules) {
        if (GetModuleHandleW(name) != nullptr) {
            return true;
        }
    }

    constexpr const wchar_t* kProxyModules[] = {
        L"dxgi.dll",
        L"d3d12.dll",
        L"d3d11.dll",
    };
    for (const wchar_t* name : kProxyModules) {
        if (module_exports_reshade(GetModuleHandleW(name))) {
            return true;
        }
    }

    // Also catch ReShade installed beside the runner executable when its proxy
    // DLL (e.g. d3d12.dll) has not been loaded yet at plugin-init time.
    wchar_t exe_buf[MAX_PATH]{};
    const DWORD exe_len = GetModuleFileNameW(nullptr, exe_buf, static_cast<DWORD>(MAX_PATH));
    if (exe_len > 0u && exe_len < MAX_PATH) {
        std::error_code ec;
        const std::filesystem::path exe_dir = std::filesystem::path(exe_buf).parent_path();
        const bool has_reshade_marker =
            std::filesystem::is_regular_file(exe_dir / L"ReShade.ini", ec) ||
            std::filesystem::is_regular_file(exe_dir / L"ReShade.log", ec) ||
            std::filesystem::is_regular_file(exe_dir / L"ReShadePreset.ini", ec);
        if (has_reshade_marker) {
            for (const wchar_t* proxy : kProxyModules) {
                if (std::filesystem::is_regular_file(exe_dir / proxy, ec)) {
                    return true;
                }
            }
        }
    }
    return false;
}

enum class OverlayPreference { Auto, ForceDx12, ForceD3D11 };

OverlayPreference read_overlay_preference() noexcept {
    char buf[32]{};
    const DWORD len = GetEnvironmentVariableA("VISE_MENU_OVERLAY", buf, static_cast<DWORD>(sizeof(buf)));
    if (len == 0u || len >= sizeof(buf)) {
        return OverlayPreference::Auto;
    }
    if (_stricmp(buf, "dx12") == 0 || _stricmp(buf, "d3d12") == 0) {
        return OverlayPreference::ForceDx12;
    }
    if (_stricmp(buf, "d3d11") == 0 || _stricmp(buf, "dx11") == 0) {
        return OverlayPreference::ForceD3D11;
    }
    return OverlayPreference::Auto;
}

} // namespace

bool MenuOverlay::start(MenuUi* ui,
                        std::function<HudState()> hud_provider,
                        std::function<void()> on_quick_waypoint,
                        std::function<void()> on_worker_exit,
                        const vise_host_api_v1* host) {
    if (started_) {
        return false;
    }

    const OverlayPreference pref = read_overlay_preference();
    const bool wine = running_under_wine();
    const bool reshade = !wine && detect_reshade();

    bool prefer_dx12 = false;
    const char* primary_reason = nullptr;
    if (pref == OverlayPreference::ForceDx12) {
        prefer_dx12 = true;
        primary_reason = "VISE_MENU_OVERLAY=dx12";
    } else if (pref == OverlayPreference::ForceD3D11) {
        prefer_dx12 = false;
        primary_reason = "VISE_MENU_OVERLAY=d3d11";
    } else if (wine) {
        prefer_dx12 = true;
        primary_reason = "Wine/Proton";
    } else if (reshade) {
        prefer_dx12 = true;
        primary_reason = "ReShade detected";
    }

    auto start_dx12 = [&](const char* reason, std::function<void()> on_install_failed = {}) {
        if (!dx12_.start(ui, hud_provider, on_quick_waypoint, on_worker_exit,
                         std::move(on_install_failed))) {
            return false;
        }
        using_dx12_ = true;
        backend_reason_ = reason;
        return true;
    };
    auto start_d3d11 = [&](const char* reason) {
        if (!d3d11_.start(ui, hud_provider, on_quick_waypoint, on_worker_exit, host)) {
            return false;
        }
        using_dx12_ = false;
        backend_reason_ = reason;
        return true;
    };

    const auto report_dx12_failure = [host] {
        vise::Host(host).log(VISE_LOG_WARN, "vise-menu: deferred DX12 overlay failed to start");
    };
    const auto fallback_to_d3d11 = [this, ui, hud_provider, on_quick_waypoint, on_worker_exit,
                                    host, report_dx12_failure] {
        report_dx12_failure();
        if (d3d11_.start(ui, hud_provider, on_quick_waypoint, on_worker_exit, host)) {
            dx12_fallback_.store(true, std::memory_order_release);
            vise::Host(host).log(VISE_LOG_INFO, "vise-menu: started D3D11 overlay fallback");
        }
    };
    const bool ok = prefer_dx12
                        ? (start_dx12(primary_reason, fallback_to_d3d11) || start_d3d11("DX12 fallback"))
                        : (start_d3d11(primary_reason) || start_dx12("D3D11 fallback", report_dx12_failure));
    started_ = ok;
    return ok;
}

void MenuOverlay::stop() {
    if (!started_) {
        return;
    }
    dx12_.stop();
    d3d11_.stop();
    dx12_fallback_.store(false, std::memory_order_release);
    backend_reason_ = nullptr;
    started_ = false;
}

} // namespace vise_menu
