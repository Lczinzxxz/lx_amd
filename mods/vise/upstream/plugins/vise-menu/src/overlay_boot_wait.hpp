#pragma once

// Shared boot gate for vise-menu's DX12 and D3D11 device creation.
// vise-menu is a separate DLL from vise_core, so it cannot see the core's
// atomics. It reads the same vise.ini knobs and polls vise_core_get_status
// (tick count, image base, runtime state) before D3D12CreateDevice or
// D3D11CreateDevice. Unit tests that do not load vise_core.dll are not gated.

#include <vise/core_config.hpp>
#include <vise/core_runtime.h>
#include <vise/overlay_boot_gate.hpp>

#ifndef WIN32_LEAN_AND_MEAN
#  define WIN32_LEAN_AND_MEAN
#endif
#ifndef NOMINMAX
#  define NOMINMAX
#endif
#include <windows.h>

#include <cstdint>
#include <cstring>
#include <filesystem>
#include <fstream>
#include <string>
#include <system_error>

namespace vise_menu {

struct OverlayBootWait {
    vise::core::OverlayBootPolicy policy{};
    int (VISE_CALL* get_status)(vise_core_status_info_t*) = nullptr;
    std::int64_t first_seen_tick_ms = 0;

    static OverlayBootWait capture() noexcept
    {
        OverlayBootWait out{};
        out.policy.defer_until_ready = true;
        out.policy.init_delay_ms = vise::core::overlay_init_delay_default_ms;
        try {
            wchar_t exe_buf[MAX_PATH]{};
            const DWORD exe_len = GetModuleFileNameW(nullptr, exe_buf, MAX_PATH);
            if (exe_len > 0u && exe_len < MAX_PATH) {
                const std::filesystem::path ini =
                    std::filesystem::path(exe_buf).parent_path() / L"vise.ini";
                std::error_code ec;
                if (std::filesystem::is_regular_file(ini, ec) && !ec) {
                    std::ifstream input(ini, std::ios::binary);
                    if (input) {
                        std::string text;
                        text.reserve(4096u);
                        char buffer[4096];
                        while (input) {
                            input.read(buffer, static_cast<std::streamsize>(sizeof(buffer)));
                            const std::streamsize got = input.gcount();
                            if (got > 0)
                                text.append(buffer, static_cast<std::size_t>(got));
                            if (text.size() >= (256u * 1024u))
                                break;
                        }
                        const auto parsed = vise::core::parse_core_config(text);
                        out.policy.defer_until_ready = parsed.config.overlay_defer_until_ready;
                        out.policy.init_delay_ms = parsed.config.overlay_init_delay_ms;
                    }
                }
            }
            if (HMODULE core = GetModuleHandleW(L"vise_core.dll")) {
                using StatusFn = int (VISE_CALL*)(vise_core_status_info_t*);
                StatusFn fn = nullptr;
                FARPROC raw = GetProcAddress(core, "vise_core_get_status");
                if (raw != nullptr) {
                    static_assert(sizeof(fn) == sizeof(raw), "status proc pointer");
                    std::memcpy(&fn, &raw, sizeof(fn));
                    out.get_status = fn;
                }
            }
        } catch (...) {
        }
        return out;
    }

    // True when a dummy device is allowed. With no vise_core.dll (overlay unit
    // tests) this stays true so start()/stop() do not wait on a game.
    bool settled() noexcept
    {
        if (!policy.defer_until_ready || get_status == nullptr)
            return true;

        vise_core_status_info_t status{};
        status.size = static_cast<std::uint32_t>(sizeof(status));
        if (get_status(&status) == 0)
            return false;

        vise::core::OverlayBootObservation obs{};
        obs.image_attached = status.matched_image_base != 0u;
        obs.runtime_active = status.state == static_cast<std::int32_t>(VISE_CORE_ACTIVE);
        obs.script_ticks = status.tick_count;
        obs.graphics_runtime_ready = true;
        obs.peer_install_pending = false;
        if (obs.script_ticks == 0u || !obs.image_attached || !obs.runtime_active) {
            first_seen_tick_ms = 0;
            return false;
        }
        const std::int64_t now = vise::core::overlay_steady_ms_now();
        if (first_seen_tick_ms <= 0)
            first_seen_tick_ms = now;
        if (now >= first_seen_tick_ms)
            obs.ms_since_first_script_tick =
                static_cast<std::uint64_t>(now - first_seen_tick_ms);
        return vise::core::evaluate_overlay_probe(policy, obs) == vise::core::OverlayProbeAction::probe;
    }
};

} // namespace vise_menu
