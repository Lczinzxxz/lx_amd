#include "runtime.hpp"

#include <vise.hpp>

#if defined(_WIN32) && !defined(PENGVIN_NATIVE)
#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#ifndef NOMINMAX
#define NOMINMAX
#endif
#include <Windows.h>
#else
#include <textures_platform.hpp>
#include <cwchar>
#ifndef _WIN32
#define _wcsicmp wcscasecmp
#endif
#endif

#include <cstdint>
#include <filesystem>
#include <mutex>
#include <string>
#include <vector>

namespace {

const vise_host_api_v1* g_host = nullptr;
vise_handle_t g_tick{};
#if !defined(_WIN32) || defined(PENGVIN_NATIVE)
// PengVIn: other mods' .dgtex files can come after init (vise_textures_plugin_reload). The mutex keeps the
// runtime's start, reload and stop apart. A reload can come from inside VISE Core's tick, so shutdown lets go
// of it before it calls Core.
std::mutex g_lifecycle_mx;
vise_textures::TargetImage g_target;
#endif

std::filesystem::path current_module_dir() {
#if !defined(_WIN32) || defined(PENGVIN_NATIVE)
    return vise_textures::platform::module_dir();
#else
    HMODULE mod = nullptr;
    if (GetModuleHandleExW(GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
                           reinterpret_cast<LPCWSTR>(&current_module_dir), &mod) == 0 ||
        mod == nullptr) {
        return std::filesystem::current_path();
    }
    wchar_t path_buf[MAX_PATH * 4u]{};
    const DWORD len = GetModuleFileNameW(mod, path_buf, static_cast<DWORD>(std::size(path_buf)));
    if (len == 0u || len >= std::size(path_buf)) {
        return std::filesystem::current_path();
    }
    return std::filesystem::path(path_buf).parent_path();
#endif
}

std::filesystem::path resolve_base_dir(const std::filesystem::path& plugin_dir) {
    const std::wstring leaf = plugin_dir.filename().wstring();
    if (leaf.size() == 7u && _wcsicmp(leaf.c_str(), L"plugins") == 0 && plugin_dir.has_parent_path()) {
        return plugin_dir.parent_path();
    }
    return plugin_dir;
}

void flush_logs(const vise_host_api_v1* host) {
    if (host == nullptr) {
        return;
    }
    std::vector<std::string> lines;
    vise_textures::drain_logs(lines);
    if (lines.empty()) {
        return;
    }
    const vise::Host api(host);
    for (const std::string& line : lines) {
        api.log(VISE_LOG_INFO, "[vise-textures] " + line);
    }
}

vise_textures::TargetImage target_from(const vise_target_image_info_v1& image) {
    vise_textures::TargetImage target{};
    target.available = true;
    target.base = static_cast<std::uintptr_t>(image.base_address);
    target.image_size = image.image_size;
    target.timestamp = image.coff_timestamp;
    if (image.build.data != nullptr) {
        target.build = std::string(vise::view(image.build));
    }
    return target;
}

void VISE_CALL on_tick(void* /*user*/, double /*dt_seconds*/) {
#if !defined(_WIN32) || defined(PENGVIN_NATIVE)
    const vise_host_api_v1* host = nullptr;
    {
        std::unique_lock<std::mutex> lifecycle(g_lifecycle_mx, std::try_to_lock);
        if (!lifecycle.owns_lock() || g_host == nullptr) {
            return;
        }
        host = g_host;
        vise_textures::tick();
    }
    flush_logs(host);
#else
    vise_textures::tick();
    flush_logs(g_host);
#endif
}

}  // namespace

// The game opens its texture pools before vise_plugin_init, which then only adds the tick.
VISE_PLUGIN_START_EARLY(const vise_target_image_info_v1* image) {
    try {
        vise_textures::start(resolve_base_dir(current_module_dir()), target_from(*image), true);
    } catch (...) {
    }
}

VISE_PLUGIN_ENTRY(const vise_host_api_v1* host, vise_plugin_info_v1* info) {
    const vise::Host api(host);
    if (const auto st = api.check(); st != VISE_OK) {
        return st;
    }
    if (g_host != nullptr) {
        return VISE_ERR_ALREADY_REGISTERED;
    }
    if (const auto st = vise::fill_info(info, "vise-textures", "0.1.0", "VISE"); st != VISE_OK) {
        return st;
    }
    if (const auto st = api.register_tick(&on_tick, nullptr, &g_tick); st != VISE_OK) {
        api.log(VISE_LOG_ERROR, "[vise-textures] could not register a tick; not loading");
        return st;
    }
#if !defined(_WIN32) || defined(PENGVIN_NATIVE)
    const std::lock_guard<std::mutex> lifecycle(g_lifecycle_mx);
#endif
    g_host = host;

    vise_textures::TargetImage target{};
    vise_target_image_info_v1 image{};
    image.size = sizeof(image);
    if (api.target_image(&image) == VISE_OK) {
        target = target_from(image);
    }
#if !defined(_WIN32) || defined(PENGVIN_NATIVE)
    g_target = target;
#endif

    try {
        const std::filesystem::path plugin_dir = current_module_dir();
        vise_textures::start(resolve_base_dir(plugin_dir), target);
    } catch (...) {
        api.log(VISE_LOG_WARN, "[vise-textures] texture setup failed; staying in standby");
    }
    return VISE_OK;
}

VISE_PLUGIN_SHUTDOWN(const vise_host_api_v1* host) {
#if !defined(_WIN32) || defined(PENGVIN_NATIVE)
    {
        const std::lock_guard<std::mutex> lifecycle(g_lifecycle_mx);
        if (g_host == nullptr || host != g_host) {
            return;
        }
        g_host = nullptr;  // blocks new reloads and ticks before unregister_tick
    }
#else
    if (g_host == nullptr || host != g_host) {
        return;
    }
#endif
    try {
        vise::Host(host).unregister_tick(g_tick);
#if !defined(_WIN32) || defined(PENGVIN_NATIVE)
        {
            const std::lock_guard<std::mutex> lifecycle(g_lifecycle_mx);
            vise_textures::stop();
        }
#else
        vise_textures::stop();
#endif
        flush_logs(host);
        vise::Host(host).log(VISE_LOG_INFO, "[vise-textures] unloaded cleanly");
    } catch (...) {
    }
    g_tick = {};
#if defined(_WIN32) && !defined(PENGVIN_NATIVE)
    g_host = nullptr;
#endif
}

#if !defined(_WIN32) || defined(PENGVIN_NATIVE)
// PengVIn: reads mods/textures again after other mods' files were put there (vise_textures_request_rescan in
// port/pengvin_vise.cpp). The plugin's tick stays registered and logs what happened. False when nothing was
// read again: the plugin is not running, or the title already opened a planned pool.
extern "C" bool vise_textures_plugin_reload() noexcept {
    try {
        const std::lock_guard<std::mutex> lifecycle(g_lifecycle_mx);
        if (g_host == nullptr) {
            return false;
        }
        return vise_textures::reload(resolve_base_dir(current_module_dir()), g_target);
    } catch (...) {
        return false;
    }
}
#endif
