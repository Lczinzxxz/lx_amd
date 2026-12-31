// VISE's DevBridge (upstream core/src/dev_bridge.cpp) on PengVIn: the listener PengVIn opens on the
// machine's 127.0.0.1, and the callbacks upstream's core_dll.cpp gives the bridge.
#pragma once

#include <vise/core_config.hpp>
#include <vise/dev_bridge.hpp>
#include <vise/log_history.hpp>
#include <vise/perf_budget.hpp>

#include <array>
#include <cstdint>
#include <functional>
#include <string>
#include <string_view>
#include <vector>

namespace vise::port {

// The mod settings' "MCP port" choices, in order; past them the bridge tries 19660..19699.
inline constexpr std::array<uint16_t, 6> kDevBridgePortPresets = {19660u, 19661u, 19662u, 19670u, 19680u, 20000u};

// The mod settings' "Screenshot backend" choices, in order.
enum class DevBridgeScreenshotBackend : uint32_t {
    Auto = 0u,
    CardGrab = 1u, // PengVIn's card grab: the frame the title presented, without overlays
    X11 = 2u,      // composited frames, taken by the MCP tooling outside the title
    Wayland = 3u,  // likewise, through the desktop portal
    Off = 4u,
};

// What the bridge reads for the life of the mod (upstream CoreRuntime's members).
struct DevBridgeSources {
    const vise::core::LogHistory* log_history = nullptr;
    std::string vise_version;
    // The mod's data folder: devbridge.json goes there for the MCP tooling. Empty: no file.
    std::string data_dir;
    std::function<uint64_t()> tick_count;
    std::function<bool()> core_active;
    std::function<uint32_t()> plugin_count;
    std::function<void(vise_log_level_t, std::string_view)> log;
};

// vise-luau's watchdog (vise_luau_dev_status of vise_luau.h).
struct DevBridgeLuauStatus {
    bool eval_active = false;
    bool eval_stalled = false;
    bool script_tick_stalled = false;
    uint32_t eval_queued = 0u;
    uint64_t eval_elapsed_ms = 0u;
    uint64_t script_tick_age_ms = 0u;
};

// What exists once the plugins have started (upstream's DevBridgeRuntimeState after the image match).
struct DevBridgeSession {
    std::string build = "unmatched";
    std::function<vise::PerfBudgetTracker::Snapshot()> perf;
    std::function<std::vector<vise::core::DevBridgePluginInfo>()> plugins;
    // vise-luau's quarantine: a faulted runtime takes no eval.
    std::function<bool()> luau_faulted;
    vise_luau_dev_list_scripts_fn luau_list_scripts = nullptr;
    vise_luau_dev_reload_fn luau_reload = nullptr;
    vise_luau_dev_eval_fn luau_eval = nullptr;
    // False when there is no watchdog reading.
    std::function<bool(DevBridgeLuauStatus&)> luau_status;
    vise_menu_dev_state_fn menu_state = nullptr;
    vise_menu_dev_action_fn menu_action = nullptr;
};

// Starts the bridge's supervisor. The bridge listens while vise.ini [dev_bridge] (or its environment
// overrides) or the "Enable MCP bridge" setting is on: the first apply runs here, later setting changes
// on the supervisor's thread.
void dev_bridge_start(const vise::core::CoreConfig& config, DevBridgeSources sources);
// The mod settings (lib.rs): any thread, before or after dev_bridge_start.
void dev_bridge_configure(bool enabled, uint32_t port_index, bool allow_eval, uint32_t screenshot_backend) noexcept;
void dev_bridge_set_session(DevBridgeSession session);
// Stops the supervisor and the bridge and removes devbridge.json; before the plugins and Core go.
void dev_bridge_stop() noexcept;

// Called for each line added to the log history: keeps its time for /v1/logs while the bridge is on.
void dev_bridge_note_log(uint64_t previous_sequence, uint64_t new_sequence) noexcept;
// Called once per overlay frame: counts frames for /v1/health's fps while the bridge is on.
void dev_bridge_note_overlay_frame() noexcept;

} // namespace vise::port
