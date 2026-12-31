#pragma once

#include <vise.h>
#include <vise/log_history.hpp>
#include <vise/perf_budget.hpp>

#include <atomic>
#include <condition_variable>
#include <cstddef>
#include <cstdint>
#include <functional>
#include <mutex>
#include <string>
#include <string_view>
#include <thread>
#include <vector>

#ifdef __cplusplus
extern "C" {
#endif

#ifndef VISE_LUAU_DEV_BRIDGE_TYPEDEFS_DEFINED
#define VISE_LUAU_DEV_BRIDGE_TYPEDEFS_DEFINED
typedef vise_status_t (VISE_CALL *vise_luau_dev_eval_fn)(
    const char* code,
    size_t code_len,
    uint32_t timeout_ms,
    char* out_json,
    size_t out_cap,
    size_t* out_len);
typedef vise_status_t (VISE_CALL *vise_luau_dev_list_scripts_fn)(
    char* out_json,
    size_t out_cap,
    size_t* out_len);
typedef vise_status_t (VISE_CALL *vise_luau_dev_reload_fn)(
    char* out_json,
    size_t out_cap,
    size_t* out_len);
typedef vise_status_t (VISE_CALL *vise_menu_dev_state_fn)(
    char* out_json,
    size_t out_cap,
    size_t* out_len);
typedef vise_status_t (VISE_CALL *vise_menu_dev_action_fn)(
    const char* kind,
    const char* key);
#endif

#ifdef __cplusplus
}
#endif

namespace vise::core {

inline constexpr uint16_t kDevBridgeDefaultPort = 19660u;
inline constexpr std::size_t kDevBridgeMaxLuauResponseBytes = 4u * 1024u * 1024u;
inline constexpr uint32_t kDevBridgeDefaultScreenshotMaxWidth = 1280u;
inline constexpr uint32_t kDevBridgeDefaultEvalTimeoutMs = 2000u;
inline constexpr uint32_t kDevBridgeMinEvalTimeoutMs = 50u;
inline constexpr uint32_t kDevBridgeMaxEvalTimeoutMs = 10000u;

// Matches VISE_ERR_BUFFER_TOO_SMALL if exposed by sdk/vise.h or vise_luau.h,
// falling back to VISE_ERR_OUT_OF_MEMORY on ABI 1.8 headers.
inline constexpr vise_status_t kDevBridgeBufferTooSmallStatus =
#if defined(VISE_ERR_BUFFER_TOO_SMALL)
    VISE_ERR_BUFFER_TOO_SMALL;
#else
    VISE_ERR_OUT_OF_MEMORY;
#endif

enum class DevBridgePixelFormat : uint8_t {
    rgba8_unorm,
    bgra8_unorm,
    r10g10b10a2_unorm,
    r16g16b16a16_float,
};

// Returns true ONLY for explicit IPv4 loopback "127.0.0.1". Rejects 0.0.0.0, ::, etc.
bool is_loopback_bind_address(std::string_view bind_address) noexcept;

// Converts a row-pitched GPU readback buffer into tightly packed RGBA8 (opaque alpha = 255).
bool convert_dxgi_rows_to_rgba8(const uint8_t* src,
                                std::size_t src_bytes,
                                uint32_t width,
                                uint32_t height,
                                uint32_t row_pitch,
                                DevBridgePixelFormat format,
                                std::vector<uint8_t>& out_rgba);

// Area/box downscales tightly packed RGBA8 to at most max_width while preserving aspect ratio.
// If max_width == 0 or src_w <= max_width, copies pixels unchanged.
bool downscale_rgba8(const uint8_t* src_rgba,
                     uint32_t src_w,
                     uint32_t src_h,
                     uint32_t max_width,
                     std::vector<uint8_t>& out_rgba,
                     uint32_t& out_w,
                     uint32_t& out_h);

uint32_t png_crc32(const uint8_t* data, std::size_t len) noexcept;
uint32_t zlib_adler32(const uint8_t* data, std::size_t len) noexcept;

// Zero-dependency RFC 2083 / RFC 1950 / RFC 1951 PNG encoder (24-bit RGB from RGBA8 input).
bool encode_png_rgba8(const uint8_t* rgba,
                      uint32_t width,
                      uint32_t height,
                      std::vector<uint8_t>& out_png);

std::string base64_encode(const uint8_t* data, std::size_t len);

struct DevBridgeConfig {
    bool enabled = false;
    std::string bind_address = "127.0.0.1";
    uint16_t port = kDevBridgeDefaultPort;
    std::string token;
    bool allow_eval = false;
};

struct DevBridgeHealth {
    std::string vise_version = "0.7.1";
    std::string build = "unmatched";
    uint64_t uptime_ms = 0u;
    uint64_t tick_count = 0u;
    double fps = 0.0;
    bool game_thread_ready = false;
    bool overlay_installed = false;
    bool luau_eval_ready = false;
    bool luau_plugin_faulted = false;
    bool luau_eval_active = false;
    bool luau_eval_stalled = false;
    bool luau_script_tick_stalled = false;
    uint32_t luau_eval_queued = 0u;
    uint64_t luau_eval_elapsed_ms = 0u;
    uint64_t luau_script_tick_age_ms = 0u;
    uint32_t plugin_count = 0u;
    bool eval_allowed = false;
    uint16_t port = 0u;
    uint16_t selected_port = 0u;
    bool port_fallback = false;
    std::string screenshot_backend;
    std::vector<std::string> screenshot_backends;
};

struct DevBridgePluginInfo {
    std::string name;
    std::string version;
    bool loaded = true;
    bool faulted = false;
};

struct DevBridgeScreenshot {
    bool ok = false;
    uint32_t width = 0u;
    uint32_t height = 0u;
    std::vector<uint8_t> rgba;
    std::string error;
    std::string backend;
    std::string crop;
    std::string scope;
    bool overlays_included = false;
};

struct DevBridgeCallbacks {
    std::function<DevBridgeHealth()> get_health;
    const LogHistory* log_history = nullptr;
    std::function<uint64_t(uint64_t seq)> lookup_log_timestamp_ms;
    std::function<vise::PerfBudgetTracker::Snapshot()> get_perf;
    std::function<std::vector<DevBridgePluginInfo>()> get_plugins;
    std::function<vise_luau_dev_list_scripts_fn()> get_luau_list_scripts;
    std::function<vise_luau_dev_reload_fn()> get_luau_reload;
    std::function<vise_luau_dev_eval_fn()> get_luau_eval;
    std::function<vise_menu_dev_state_fn()> get_menu_state;
    std::function<vise_menu_dev_action_fn()> get_menu_action;
    std::function<DevBridgeScreenshot(std::string_view scope, uint32_t timeout_ms)> capture_screenshot;
    std::function<vise_luau_dev_eval_fn()> get_luau_inspect_eval;
    std::function<void(vise_log_level_t, std::string_view)> log;
};

// Opt-in loopback-only (127.0.0.1) HTTP/1.1 + JSON debug server for live inspection,
// screenshots, log streaming, performance budgets, script reload, and Luau eval.
class DevBridge {
public:
    DevBridge() noexcept;
    ~DevBridge() noexcept;

    DevBridge(const DevBridge&) = delete;
    DevBridge& operator=(const DevBridge&) = delete;
    DevBridge(DevBridge&&) = delete;
    DevBridge& operator=(DevBridge&&) = delete;

    // Starts the loopback HTTP listener. Rejects any non-127.0.0.1 bind_address.
    // Returns false and populates out_error on failure.
    bool start(const DevBridgeConfig& config,
               DevBridgeCallbacks callbacks,
               std::string* out_error = nullptr);

    // Stops accepting connections, joins active handlers, and closes the socket. Idempotent.
    void stop() noexcept;

    bool running() const noexcept;
    uint16_t bound_port() const noexcept;
    void set_allow_eval(bool allowed) noexcept;
    bool allow_eval() const noexcept;

private:
    struct HttpRequest;
    struct HttpResponse;

    void accept_loop() noexcept;
    void handle_client(intptr_t client_socket) noexcept;
    HttpResponse route_request(const HttpRequest& req);
    HttpResponse handle_health() const;
    HttpResponse handle_logs(std::string_view query) const;
    HttpResponse handle_perf() const;
    HttpResponse handle_plugins() const;
    HttpResponse handle_scripts() const;
    HttpResponse handle_reload() const;
    HttpResponse handle_eval(std::string_view body) const;
    HttpResponse handle_inspect_player() const;
    HttpResponse handle_inspect_anim(std::string_view body) const;
    HttpResponse handle_menu() const;
    HttpResponse handle_menu_action(std::string_view body) const;
    HttpResponse handle_social() const;
    HttpResponse handle_screenshot(std::string_view query) const;
    bool check_auth(const HttpRequest& req) const noexcept;
    void close_listen_socket() noexcept;

    DevBridgeConfig config_{};
    DevBridgeCallbacks callbacks_{};
    std::atomic<bool> allow_eval_{false};
    std::atomic<bool> running_{false};
    std::atomic<bool> stop_requested_{false};
    std::atomic<uint16_t> bound_port_{0u};
    std::atomic<intptr_t> listen_socket_{-1};
    // Winsock start-up state: read and written only on Windows.
    [[maybe_unused]] bool wsa_initialized_ = false;
    std::thread accept_thread_;
    std::mutex worker_mutex_;
    std::condition_variable worker_cv_;
    uint32_t active_workers_ = 0u;
};

} // namespace vise::core
