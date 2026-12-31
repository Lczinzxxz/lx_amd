// VISE's DevBridge on PengVIn. Upstream core_dll.cpp starts the bridge from its worker and hands it
// callbacks over CoreRuntime; here the same callbacks read the port's state through DevBridgeSources,
// and the listener comes from PengVIn: the title has a network of its own, so a socket bound inside it
// cannot be reached from the machine.
//
// Two switches turn the bridge on: upstream's vise.ini [dev_bridge] (its port and token, as upstream),
// and the mod settings' "Enable MCP bridge" (a preset port with fallbacks, and a fresh session token
// unless vise.ini or the environment gives one). A supervisor thread applies setting changes, so a
// restart that waits for in-flight requests never holds the thread that changed the setting.
// devbridge.json in the mod's data folder tells the MCP tooling (tools/vise-mcp) the port and token.
#include "dev_bridge_platform.hpp"
#include "pengvin_host.hpp"

#include <algorithm>
#include <atomic>
#include <cerrno>
#include <chrono>
#include <condition_variable>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <filesystem>
#include <fstream>
#include <memory>
#include <mutex>
#include <optional>
#include <random>
#ifdef _WIN32
#  include <process.h>
#  include <windows.h>
#else
#  include <fcntl.h>
#  include <sys/random.h>
#  include <sys/stat.h>
#  include <unistd.h>
#endif
#include <thread>
#include <utility>

namespace vise::port {
namespace {

struct LogTimestampSlot {
    uint64_t seq = 0u;
    uint64_t timestamp_ms = 0u;
};

struct BridgeState {
    std::mutex mutex;
    DevBridgeSession session;
};

// Set while the bridge runs: the per-line and per-frame notes cost one load otherwise.
std::atomic<bool> g_active{false};
std::unique_ptr<vise::core::DevBridge> g_bridge; // g_apply_mutex
BridgeState g_state;
DevBridgeSources g_sources;
bool g_overlay_enabled = false;
std::chrono::steady_clock::time_point g_start_time{};

// vise.ini [dev_bridge], after its environment overrides (set by dev_bridge_start).
bool g_ini_enabled = false;
uint16_t g_ini_port = vise::core::kDevBridgeDefaultPort;
std::string g_ini_token;

// The mod settings (dev_bridge_configure).
std::atomic<bool> g_setting_enabled{false};
std::atomic<uint32_t> g_setting_port_index{0u};
std::atomic<bool> g_setting_allow_eval{false};
std::atomic<uint32_t> g_setting_backend{0u};

// Supervisor: wakes when the settings change (g_settings_version) or the bridge stops.
std::mutex g_apply_mutex; // the bridge's start and stop, and the fields below
std::mutex g_wake_mutex;
std::condition_variable g_wake_cv;
std::atomic<uint64_t> g_settings_version{0u};
std::atomic<bool> g_supervisor_stop{false};
std::thread g_supervisor;
bool g_started = false;                  // g_apply_mutex: dev_bridge_start ran
std::string g_applied_key;               // g_apply_mutex: what the running bridge was started for
std::string g_port_file;                 // g_apply_mutex
uint64_t g_generation = 0u;              // g_apply_mutex
std::atomic<uint16_t> g_selected_port{0u};
std::atomic<bool> g_port_fallback{false};

// dev_bridge_listen's last failure was one no other port fixes (no listener from the host).
thread_local bool t_listen_unavailable = false;

std::mutex g_log_ts_mutex;
std::array<LogTimestampSlot, VISE_LOG_HISTORY_LINES> g_log_timestamps{};

// Upstream Dx12ImGuiOverlay::on_present's frame rate: frames over windows of at least 500 ms.
std::atomic<uint32_t> g_fps_x100{0u};
std::atomic<bool> g_overlay_seen{false};
uint64_t g_fps_window_start_ms = 0u; // overlay thread
uint32_t g_fps_window_frames = 0u;   // overlay thread

// One screenshot at a time; PengVIn's notify wakes the waiting request.
std::mutex g_capture_mutex;
std::mutex g_grab_mutex;
std::condition_variable g_grab_cv;
bool g_grab_ready = false; // g_grab_mutex
uint32_t g_grab_seq = 0u;  // g_capture_mutex

struct TakenFrame {
    uint32_t seq = 0u;
    uint32_t width = 0u;
    uint32_t height = 0u;
    std::vector<uint8_t> rgba;
};

uint64_t steady_ms() noexcept
{
    return static_cast<uint64_t>(std::chrono::duration_cast<std::chrono::milliseconds>(
                                     std::chrono::steady_clock::now().time_since_epoch())
                                     .count());
}

void log_line(vise_log_level_t level, const std::string& text)
{
    if (g_sources.log)
        g_sources.log(level, text);
}

void grab_notify(uintptr_t) noexcept
{
    {
        std::lock_guard<std::mutex> lock(g_grab_mutex);
        g_grab_ready = true;
    }
    g_grab_cv.notify_all();
}

void grab_take(uintptr_t user, uint32_t seq, uint32_t width, uint32_t height, bool, const uint32_t (*)[4],
               const uint8_t* rgba, size_t rgba_len) noexcept
{
    auto& out = *reinterpret_cast<TakenFrame*>(user);
    out.seq = seq;
    out.width = width;
    out.height = height;
    out.rgba.clear();
    const uint64_t need = static_cast<uint64_t>(width) * static_cast<uint64_t>(height) * 4u;
    if (rgba == nullptr || need == 0u || rgba_len < need)
        return;
    try {
        out.rgba.assign(rgba, rgba + need);
    } catch (...) {
        out.rgba.clear();
    }
}

const pengvin_host_api_t* card_grab_host() noexcept
{
    const pengvin_host_api_t* host = PENGVIN_VISE_HOST_WITH(gpu_ext);
    if (host == nullptr || !host->gpu_ext.card_grab_set_notify || !host->gpu_ext.card_grab_request_cropped ||
        !host->gpu_ext.card_grab_take_cropped)
        return nullptr;
    return host;
}

// Upstream reads the swap chain's back buffer after VISE's ImGui drew; PengVIn's card grab reads the
// frame the title presented, which has no overlay in it: scope "game".
void capture_card_grab(uint32_t timeout_ms, vise::core::DevBridgeScreenshot& out)
{
    if (!g_overlay_enabled || !g_overlay_seen.load(std::memory_order_acquire)) {
        out.error = "VISE overlay is not installed";
        return;
    }
    const pengvin_host_api_t* host = card_grab_host();
    if (host == nullptr) {
        out.error = "host has no frame capture";
        return;
    }
    const auto& gpu = host->gpu_ext;
    std::lock_guard<std::mutex> capture_lock(g_capture_mutex);
    if (++g_grab_seq == 0u)
        g_grab_seq = 1u;
    const uint32_t seq = g_grab_seq;
    {
        std::lock_guard<std::mutex> lock(g_grab_mutex);
        g_grab_ready = false;
    }
    gpu.card_grab_request_cropped(gpu.ctx, seq, false, nullptr);
    const auto deadline = std::chrono::steady_clock::now() + std::chrono::milliseconds(timeout_ms);
    TakenFrame frame{};
    for (;;) {
        {
            std::unique_lock<std::mutex> lock(g_grab_mutex);
            if (!g_grab_cv.wait_until(lock, deadline, [] { return g_grab_ready; })) {
                lock.unlock();
                gpu.card_grab_request_cropped(gpu.ctx, 0u, false, nullptr);
                out.error = "timed out waiting for a presented frame";
                return;
            }
            g_grab_ready = false;
        }
        // A frame an earlier, timed-out request asked for may come first: it is dropped.
        frame = TakenFrame{};
        if (gpu.card_grab_take_cropped(gpu.ctx, &grab_take, reinterpret_cast<uintptr_t>(&frame)) &&
            frame.seq == seq)
            break;
    }
    if (frame.width == 0u || frame.height == 0u || frame.rgba.empty()) {
        out.error = "the presented frame could not be read back";
        return;
    }
    out.ok = true;
    out.width = frame.width;
    out.height = frame.height;
    out.rgba = std::move(frame.rgba);
    out.backend = "pengvin_card_grab";
    out.crop = "full";
    out.overlays_included = false;
}

// Scope "game" is the card grab. Scope "composited" (with VISE's and the mods' overlays) is a capture of
// the display, which the MCP tooling takes outside the title (x11_capture.py, wayland_capture.py): no
// display library is loaded into the title for it. The answer names the helper that has to take it.
vise::core::DevBridgeScreenshot capture_screenshot(std::string_view scope, uint32_t timeout_ms)
{
    vise::core::DevBridgeScreenshot out{};
    out.scope = std::string(scope);
    const auto backend = static_cast<DevBridgeScreenshotBackend>(g_setting_backend.load(std::memory_order_acquire));
    if (backend == DevBridgeScreenshotBackend::Off) {
        out.error = "screenshot backend is disabled in settings (mcp_screenshot_backend = Off)";
        return out;
    }
    if (scope == "game") {
        if (backend == DevBridgeScreenshotBackend::X11 || backend == DevBridgeScreenshotBackend::Wayland) {
            out.error =
                "game-scope display fallback is provided by the host helper; request composited scope or use Auto";
            return out;
        }
        capture_card_grab(timeout_ms, out);
        return out;
    }
    if (backend == DevBridgeScreenshotBackend::CardGrab) {
        out.error = "composited screenshots require X11/Wayland capture; pengvin_card_grab omits mod overlays";
        return out;
    }
    out.backend = "helper";
    out.crop = "pending";
    out.overlays_included = true;
    out.error = "composited screenshot capture is provided by the host helper (x11_capture.py / wayland_capture.py)";
    return out;
}

std::string backend_name(uint32_t backend)
{
    switch (static_cast<DevBridgeScreenshotBackend>(backend)) {
    case DevBridgeScreenshotBackend::CardGrab: return "pengvin";
    case DevBridgeScreenshotBackend::X11: return "x11";
    case DevBridgeScreenshotBackend::Wayland: return "wayland";
    case DevBridgeScreenshotBackend::Off: return "off";
    default: return "auto";
    }
}

vise::core::DevBridgeCallbacks make_callbacks()
{
    vise::core::DevBridgeCallbacks cb{};
    cb.log_history = g_sources.log_history;
    cb.lookup_log_timestamp_ms = [](uint64_t seq) -> uint64_t {
        std::lock_guard<std::mutex> lock(g_log_ts_mutex);
        const auto& slot = g_log_timestamps[static_cast<std::size_t>(seq % VISE_LOG_HISTORY_LINES)];
        return slot.seq == seq ? slot.timestamp_ms : 0u;
    };
    cb.log = [](vise_log_level_t level, std::string_view msg) {
        if (g_sources.log)
            g_sources.log(level, msg);
    };
    cb.get_health = []() {
        vise::core::DevBridgeHealth h{};
        h.vise_version = g_sources.vise_version;
        const auto now = std::chrono::steady_clock::now();
        if (now >= g_start_time)
            h.uptime_ms = static_cast<uint64_t>(
                std::chrono::duration_cast<std::chrono::milliseconds>(now - g_start_time).count());
        std::function<bool()> luau_faulted;
        std::function<bool(DevBridgeLuauStatus&)> luau_status;
        bool luau_ready = false;
        {
            std::lock_guard<std::mutex> lock(g_state.mutex);
            h.build = g_state.session.build;
            luau_ready = g_state.session.luau_eval != nullptr;
            luau_faulted = g_state.session.luau_faulted;
            luau_status = g_state.session.luau_status;
        }
        h.luau_plugin_faulted = luau_faulted && luau_faulted();
        if (h.luau_plugin_faulted)
            luau_ready = false;
        DevBridgeLuauStatus status{};
        if (luau_status && luau_status(status)) {
            h.luau_eval_active = status.eval_active;
            h.luau_eval_queued = status.eval_queued;
            h.luau_eval_stalled = status.eval_stalled;
            h.luau_script_tick_stalled = status.script_tick_stalled;
            h.luau_eval_elapsed_ms = status.eval_elapsed_ms;
            h.luau_script_tick_age_ms = status.script_tick_age_ms;
            if (status.eval_stalled || status.script_tick_stalled)
                luau_ready = false;
        }
        h.luau_eval_ready = luau_ready;
        h.tick_count = g_sources.tick_count ? g_sources.tick_count() : 0u;
        h.game_thread_ready = g_sources.core_active && g_sources.core_active() && h.tick_count > 0u;
        h.plugin_count = g_sources.plugin_count ? g_sources.plugin_count() : 0u;
        if (g_overlay_enabled && g_overlay_seen.load(std::memory_order_acquire)) {
            h.overlay_installed = true;
            h.fps = static_cast<double>(g_fps_x100.load(std::memory_order_relaxed)) / 100.0;
        }
        h.eval_allowed = g_setting_allow_eval.load(std::memory_order_acquire);
        h.selected_port = g_selected_port.load(std::memory_order_acquire);
        h.port_fallback = g_port_fallback.load(std::memory_order_acquire);
        h.screenshot_backend = backend_name(g_setting_backend.load(std::memory_order_acquire));
        h.screenshot_backends = {"pengvin_card_grab", "x11_host_helper", "wayland_portal_helper"};
        return h;
    };
    cb.get_perf = []() {
        std::function<vise::PerfBudgetTracker::Snapshot()> perf;
        {
            std::lock_guard<std::mutex> lock(g_state.mutex);
            perf = g_state.session.perf;
        }
        return perf ? perf() : vise::PerfBudgetTracker::Snapshot{};
    };
    cb.get_plugins = []() {
        std::function<std::vector<vise::core::DevBridgePluginInfo>()> plugins;
        {
            std::lock_guard<std::mutex> lock(g_state.mutex);
            plugins = g_state.session.plugins;
        }
        return plugins ? plugins() : std::vector<vise::core::DevBridgePluginInfo>{};
    };
    cb.get_luau_list_scripts = []() {
        std::lock_guard<std::mutex> lock(g_state.mutex);
        return g_state.session.luau_list_scripts;
    };
    cb.get_luau_reload = []() {
        std::lock_guard<std::mutex> lock(g_state.mutex);
        return g_state.session.luau_reload;
    };
    cb.get_luau_eval = []() {
        std::lock_guard<std::mutex> lock(g_state.mutex);
        return g_state.session.luau_eval;
    };
    // /v1/inspect/*: fixed snippets the bridge writes itself, so they run without "Allow Luau eval".
    cb.get_luau_inspect_eval = []() {
        std::lock_guard<std::mutex> lock(g_state.mutex);
        return g_state.session.luau_eval;
    };
    cb.get_menu_state = []() {
        std::lock_guard<std::mutex> lock(g_state.mutex);
        return g_state.session.menu_state;
    };
    cb.get_menu_action = []() {
        std::lock_guard<std::mutex> lock(g_state.mutex);
        return g_state.session.menu_action;
    };
    cb.capture_screenshot = [](std::string_view scope, uint32_t timeout_ms) {
        return capture_screenshot(scope, timeout_ms);
    };
    return cb;
}

std::string json_escape(std::string_view value)
{
    std::string out;
    out.reserve(value.size() + 8u);
    for (const unsigned char ch : value) {
        switch (ch) {
        case '"': out += "\\\""; break;
        case '\\': out += "\\\\"; break;
        case '\n': out += "\\n"; break;
        case '\r': out += "\\r"; break;
        case '\t': out += "\\t"; break;
        default:
            if (ch < 0x20u) {
                char buf[7]{};
                std::snprintf(buf, sizeof(buf), "\\u%04x", static_cast<unsigned>(ch));
                out += buf;
            } else {
                out.push_back(static_cast<char>(ch));
            }
            break;
        }
    }
    return out;
}

// 32 random bytes as hex, for a session token nobody configured.
std::string session_token()
{
    std::array<unsigned char, 32> bytes{};
#ifdef _WIN32
    std::random_device rd;
    for (auto& b : bytes)
        b = static_cast<unsigned char>(rd());
#else
    std::size_t got = 0u;
    while (got < bytes.size()) {
        const ssize_t n = ::getrandom(bytes.data() + got, bytes.size() - got, 0);
        if (n > 0) {
            got += static_cast<std::size_t>(n);
            continue;
        }
        if (n < 0 && errno == EINTR)
            continue;
        break;
    }
    if (got != bytes.size()) {
        std::ifstream in("/dev/urandom", std::ios::binary);
        if (!in.read(reinterpret_cast<char*>(bytes.data()), static_cast<std::streamsize>(bytes.size()))) {
            std::random_device rd;
            for (auto& b : bytes)
                b = static_cast<unsigned char>(rd());
        }
    }
#endif
    static constexpr char kHex[] = "0123456789abcdef";
    std::string out;
    out.reserve(bytes.size() * 2u);
    for (const unsigned char b : bytes) {
        out.push_back(kHex[b >> 4u]);
        out.push_back(kHex[b & 0x0Fu]);
    }
    return out;
}

void clear_port_file() noexcept
{
    if (!g_port_file.empty()) {
#ifdef _WIN32
        std::error_code ec;
        std::filesystem::remove(std::filesystem::path(g_port_file), ec);
#else
        (void)::unlink(g_port_file.c_str());
#endif
    }
}

// devbridge.json, owner-only, replaced in one rename. "listener": the port is on the machine's own
// loopback, so the tooling connects to it directly and enters no namespace.
void write_port_file(uint16_t port, uint16_t selected, bool fallback, const std::string& token) noexcept
{
    if (g_port_file.empty())
        return;
    try {
        const std::string tmp = g_port_file + ".tmp";
        const auto ms = std::chrono::duration_cast<std::chrono::milliseconds>(
                            std::chrono::system_clock::now().time_since_epoch())
                            .count();
#ifdef _WIN32
        const long long pid = static_cast<long long>(::GetCurrentProcessId());
#else
        const long long pid = static_cast<long long>(::getpid());
#endif
        const std::string json = "{\"port\":" + std::to_string(port) + ",\"selected_port\":" +
                                 std::to_string(selected) + ",\"fallback\":" + (fallback ? "true" : "false") +
                                 ",\"listener\":\"host_loopback\",\"pid\":" +
                                 std::to_string(pid) +
                                 ",\"generation\":" + std::to_string(g_generation) +
                                 ",\"started_at\":" + std::to_string(ms) + ",\"token\":\"" + json_escape(token) +
                                 "\"}\n";
#ifdef _WIN32
        std::error_code ec;
        const std::filesystem::path tmp_path(tmp);
        const std::filesystem::path dst_path(g_port_file);
        std::filesystem::remove(tmp_path, ec);
        bool ok = false;
        {
            std::ofstream out(tmp_path, std::ios::binary | std::ios::trunc);
            out.write(json.data(), static_cast<std::streamsize>(json.size()));
            out.flush();
            ok = static_cast<bool>(out);
        }
        if (!ok || ::MoveFileExW(tmp_path.c_str(), dst_path.c_str(),
                                 MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH) == 0) {
            std::filesystem::remove(tmp_path, ec);
        }
#else
        (void)::unlink(tmp.c_str());
        const int fd = ::open(tmp.c_str(), O_WRONLY | O_CREAT | O_TRUNC | O_CLOEXEC | O_NOFOLLOW, 0600);
        if (fd < 0)
            return;
        std::size_t written = 0u;
        bool ok = true;
        while (written < json.size()) {
            const ssize_t n = ::write(fd, json.data() + written, json.size() - written);
            if (n > 0) {
                written += static_cast<std::size_t>(n);
                continue;
            }
            if (n < 0 && errno == EINTR)
                continue;
            ok = false;
            break;
        }
        if (ok)
            (void)::fsync(fd);
        (void)::close(fd);
        if (!ok || ::rename(tmp.c_str(), g_port_file.c_str()) != 0)
            (void)::unlink(tmp.c_str());
#endif
    } catch (...) {
    }
}

std::optional<uint16_t> env_port() noexcept
{
    const char* raw = std::getenv("VISE_DEV_BRIDGE_PORT");
    if (raw == nullptr || *raw == '\0')
        return std::nullopt;
    char* end = nullptr;
    const long value = std::strtol(raw, &end, 10);
    if (end == raw || *end != '\0' || value < 1024 || value > 65535)
        return std::nullopt;
    return static_cast<uint16_t>(value);
}

void stop_bridge_locked() noexcept
{
    if (!g_bridge)
        return;
    g_bridge->stop();
    g_bridge.reset();
    clear_port_file();
    if (const pengvin_host_api_t* host = card_grab_host())
        host->gpu_ext.card_grab_set_notify(host->gpu_ext.ctx, nullptr, 0u);
    g_active.store(false, std::memory_order_release);
    g_selected_port.store(0u, std::memory_order_release);
    g_port_fallback.store(false, std::memory_order_release);
    g_applied_key.clear();
}

// Brings the bridge in line with vise.ini and the settings. Under g_apply_mutex.
void apply_locked()
{
    const bool allow_eval = g_setting_allow_eval.load(std::memory_order_acquire);
    if (g_bridge)
        g_bridge->set_allow_eval(allow_eval);

    const bool setting_on = g_setting_enabled.load(std::memory_order_acquire);
    const uint32_t index = std::min<uint32_t>(g_setting_port_index.load(std::memory_order_acquire),
                                              static_cast<uint32_t>(kDevBridgePortPresets.size() - 1u));
    if (!g_ini_enabled && !setting_on) {
        if (g_bridge) {
            stop_bridge_locked();
            log_line(VISE_LOG_INFO, "DevBridge HTTP server stopped");
        }
        return;
    }

    // vise.ini's [dev_bridge] keeps upstream's one port; the setting picks a preset and falls back.
    const bool from_ini = g_ini_enabled;
    const uint16_t selected = from_ini ? g_ini_port : kDevBridgePortPresets[index];
    const std::string key = from_ini ? std::string("ini") : "setting:" + std::to_string(index);
    if (g_bridge && g_applied_key == key)
        return;
    if (g_bridge)
        stop_bridge_locked();

    std::vector<uint16_t> candidates;
    const auto add = [&candidates](uint16_t p) {
        if (std::find(candidates.begin(), candidates.end(), p) == candidates.end())
            candidates.push_back(p);
    };
    if (from_ini) {
        add(selected);
    } else {
        if (const auto port = env_port())
            add(*port);
        add(selected);
        for (const uint16_t p : kDevBridgePortPresets)
            add(p);
        for (uint16_t p = 19660u; p <= 19699u; ++p)
            add(p);
    }
    // vise.ini (or VISE_DEV_BRIDGE_TOKEN) may leave the bridge without auth, as upstream; the setting
    // never does: it makes a session token for devbridge.json.
    const std::string token = (from_ini || !g_ini_token.empty()) ? g_ini_token : session_token();

    g_start_time = std::chrono::steady_clock::now();
    g_fps_x100.store(0u, std::memory_order_relaxed);
    g_overlay_seen.store(false, std::memory_order_relaxed);
    g_active.store(true, std::memory_order_release);
    if (const pengvin_host_api_t* host = card_grab_host())
        host->gpu_ext.card_grab_set_notify(host->gpu_ext.ctx, &grab_notify, 0u);

    std::string last_error;
    for (const uint16_t candidate : candidates) {
        vise::core::DevBridgeConfig cfg{};
        cfg.enabled = true;
        cfg.bind_address = "127.0.0.1";
        cfg.port = candidate;
        cfg.token = token;
        cfg.allow_eval = allow_eval;
        auto bridge = std::make_unique<vise::core::DevBridge>();
        t_listen_unavailable = false;
        std::string err;
        if (bridge->start(cfg, make_callbacks(), &err)) {
            const bool fallback = candidate != selected;
            const uint16_t bound = bridge->bound_port();
            g_bridge = std::move(bridge);
            g_applied_key = key;
            ++g_generation;
            g_selected_port.store(selected, std::memory_order_release);
            g_port_fallback.store(fallback, std::memory_order_release);
            write_port_file(bound, selected, fallback, token);
            log_line(VISE_LOG_INFO, "DevBridge HTTP server listening on http://127.0.0.1:" +
                                        std::to_string(bound) +
                                        (fallback ? " (fallback from " + std::to_string(selected) + ")" : "") +
                                        (token.empty() ? " (no auth token)" : " (bearer auth enabled)"));
            return;
        }
        last_error = err;
        // No other port gets a listener the host does not give.
        if (t_listen_unavailable)
            break;
    }
    if (candidates.size() == 1u || t_listen_unavailable)
        log_line(VISE_LOG_WARN, "DevBridge failed to start: " + last_error);
    else
        log_line(VISE_LOG_WARN, "DevBridge failed to start on any candidate port: " + last_error);
    if (const pengvin_host_api_t* host = card_grab_host())
        host->gpu_ext.card_grab_set_notify(host->gpu_ext.ctx, nullptr, 0u);
    // Tried again when a setting changes.
    g_active.store(false, std::memory_order_release);
}

void supervisor_loop() noexcept
{
    uint64_t seen = g_settings_version.load(std::memory_order_acquire);
    for (;;) {
        {
            std::unique_lock<std::mutex> lock(g_wake_mutex);
            g_wake_cv.wait(lock, [&seen] {
                return g_supervisor_stop.load(std::memory_order_acquire) ||
                       g_settings_version.load(std::memory_order_acquire) != seen;
            });
        }
        if (g_supervisor_stop.load(std::memory_order_acquire))
            return;
        seen = g_settings_version.load(std::memory_order_acquire);
        try {
            std::lock_guard<std::mutex> lock(g_apply_mutex);
            apply_locked();
        } catch (...) {
        }
    }
}

void wake_supervisor() noexcept
{
    { std::lock_guard<std::mutex> lock(g_wake_mutex); }
    g_wake_cv.notify_all();
}

} // namespace

int dev_bridge_listen(uint16_t port, uint32_t backlog, std::string& error) noexcept
{
    try {
        const pengvin_host_api_t* host = PENGVIN_VISE_HOST_WITH(net);
        if (host == nullptr || !host->net.listen_host_loopback) {
            t_listen_unavailable = true;
            error = "host has no host-loopback listener";
            return -1;
        }
        const int32_t fd = host->net.listen_host_loopback(host->net.ctx, port, backlog, nullptr);
        if (fd >= 0)
            return fd;
        switch (-fd) {
        case ENOSYS:
            t_listen_unavailable = true;
            error = "host has no host-loopback listener";
            break;
        case EACCES:
            t_listen_unavailable = true;
            error = "host refused the host-loopback listener (mod.toml has no network = true)";
            break;
        default:
            // Upstream's bind failure line.
            error = "failed to bind 127.0.0.1:" + std::to_string(port);
            break;
        }
    } catch (...) {
    }
    return -1;
}

void dev_bridge_start(const vise::core::CoreConfig& config, DevBridgeSources sources)
{
    std::lock_guard<std::mutex> lock(g_apply_mutex);
    if (g_started)
        return;
    g_started = true;
    g_sources = std::move(sources);
    g_overlay_enabled = config.enable_overlay;
    g_ini_enabled = config.dev_bridge_enabled;
    g_ini_port = config.dev_bridge_port;
    g_ini_token = config.dev_bridge_token;
    g_port_file = g_sources.data_dir.empty() ? std::string() : g_sources.data_dir + "/devbridge.json";
    {
        std::lock_guard<std::mutex> state_lock(g_state.mutex);
        g_state.session = DevBridgeSession{};
    }
    g_fps_window_start_ms = 0u;
    g_fps_window_frames = 0u;
    g_applied_key.clear();
    apply_locked();

    g_supervisor_stop.store(false, std::memory_order_release);
    static std::atomic<bool> atexit_registered{false};
    if (!atexit_registered.exchange(true, std::memory_order_acq_rel)) {
        // A process that exits without the mod's shutdown still joins the thread (a joinable
        // std::thread at exit ends the process).
        std::atexit([] { dev_bridge_stop(); });
    }
    try {
        g_supervisor = std::thread(supervisor_loop);
    } catch (...) {
        log_line(VISE_LOG_WARN, "DevBridge supervisor thread could not be started; setting changes apply at restart");
    }
}

void dev_bridge_configure(bool enabled, uint32_t port_index, bool allow_eval, uint32_t screenshot_backend) noexcept
{
    g_setting_enabled.store(enabled, std::memory_order_release);
    g_setting_port_index.store(port_index, std::memory_order_release);
    g_setting_allow_eval.store(allow_eval, std::memory_order_release);
    g_setting_backend.store(screenshot_backend, std::memory_order_release);
    g_settings_version.fetch_add(1u, std::memory_order_acq_rel);
    wake_supervisor();
}

void dev_bridge_set_session(DevBridgeSession session)
{
    std::lock_guard<std::mutex> lock(g_state.mutex);
    g_state.session = std::move(session);
}

void dev_bridge_stop() noexcept
{
    g_supervisor_stop.store(true, std::memory_order_release);
    wake_supervisor();
    if (g_supervisor.joinable() && g_supervisor.get_id() != std::this_thread::get_id())
        g_supervisor.join();
    {
        std::lock_guard<std::mutex> lock(g_state.mutex);
        g_state.session = DevBridgeSession{};
    }
    std::lock_guard<std::mutex> lock(g_apply_mutex);
    stop_bridge_locked();
    g_port_file.clear();
    g_sources = DevBridgeSources{};
    g_started = false;
}

void dev_bridge_note_log(uint64_t previous_sequence, uint64_t new_sequence) noexcept
{
    if (!g_active.load(std::memory_order_acquire) || new_sequence <= previous_sequence)
        return;
    const uint64_t now_ms = static_cast<uint64_t>(std::chrono::duration_cast<std::chrono::milliseconds>(
                                                      std::chrono::system_clock::now().time_since_epoch())
                                                      .count());
    std::lock_guard<std::mutex> lock(g_log_ts_mutex);
    const uint64_t count = new_sequence - previous_sequence;
    const uint64_t first =
        count > VISE_LOG_HISTORY_LINES ? new_sequence - VISE_LOG_HISTORY_LINES + 1u : previous_sequence + 1u;
    for (uint64_t s = first; s <= new_sequence; ++s)
        g_log_timestamps[static_cast<std::size_t>(s % VISE_LOG_HISTORY_LINES)] = {s, now_ms};
}

void dev_bridge_note_overlay_frame() noexcept
{
    if (!g_active.load(std::memory_order_relaxed))
        return;
    g_overlay_seen.store(true, std::memory_order_release);
    const uint64_t now_ms = steady_ms();
    if (g_fps_window_start_ms == 0u) {
        g_fps_window_start_ms = now_ms;
        g_fps_window_frames = 0u;
        return;
    }
    ++g_fps_window_frames;
    const uint64_t elapsed_ms = now_ms - g_fps_window_start_ms;
    if (elapsed_ms >= 500u) {
        const double fps = (static_cast<double>(g_fps_window_frames) * 1000.0) / static_cast<double>(elapsed_ms);
        g_fps_x100.store(static_cast<uint32_t>(std::clamp(fps * 100.0, 0.0, 1000000.0)), std::memory_order_relaxed);
        g_fps_window_start_ms = now_ms;
        g_fps_window_frames = 0u;
    }
}

} // namespace vise::port
