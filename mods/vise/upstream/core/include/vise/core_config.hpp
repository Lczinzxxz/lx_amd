#pragma once

#include <vise.h>

#include <vise/frame_gen_compat.hpp>
#include <vise/game_input_pad.hpp>
#include <vise/overlay_boot_gate.hpp>

#include <cstdint>
#include <filesystem>
#include <string>
#include <string_view>

namespace vise::core {

// When script ticks run inside the game (the script-thread hook).
//   frame: once per game frame, at whatever rate the game runs.
//   fixed: at tick_hz, as before game_tick existed.
// tick_hz always sets the worker-thread loop of hosts without the hook, and
// the hook's rate while it looks for the game's gameplay script thread.
enum class GameTick : uint8_t {
    frame,
    fixed,
};

inline constexpr uint32_t text_label_default_overrides = 1024u;
inline constexpr uint32_t text_label_min_overrides = 1u;
inline constexpr uint32_t text_label_max_overrides_upper = 4096u;
inline constexpr uint32_t text_label_default_store_kib = 256u;
inline constexpr uint32_t text_label_min_store_kib = 64u;
inline constexpr uint32_t text_label_max_store_kib = 2048u;
inline constexpr uint16_t dev_bridge_default_port = 19660u;

struct CoreConfig {
    uint32_t tick_hz = 60;
    GameTick game_tick = GameTick::frame;
    uint32_t poll_interval_ms = 25;
    vise_log_level_t min_log_level = VISE_LOG_INFO;
    bool enable_luau_watch = true;
    bool enable_plugin_watch = false;
    // `enable_overlay` or the alias `overlay_enabled`. When false, vise_core
    // never creates a dummy D3D12 device. vise-menu's own D3D11 window is separate.
    bool enable_overlay = true;
    // Default true. The DX12/D3D11 dummy device waits until the matched game
    // image is active and the first script tick has run, then
    // `overlay_init_delay_ms`. VODKA 0.7.7 + NVIDIA driver 621.x deadlocks in
    // nvwgf2umx (PipelineMake / PipelineWait) if D3D12CreateDevice runs while
    // boot shaders are compiling. That window is "D3D12Core loaded + a visible
    // window", which is exactly when VISE 0.8.0 started probing. VISE 0.7.1
    // did not. Set false only to restore that early probe.
    bool overlay_defer_until_ready = true;
    // Milliseconds after the first script tick before the dummy device probe.
    // 0 probes on the tick itself. Range [0, 120000].
    uint32_t overlay_init_delay_ms = overlay_init_delay_default_ms;
    // `frame_gen_compat` = auto | safe | off. See FrameGenCompatMode.
    // auto is the default. Frame generation stays enableable when nothing needs
    // the in-process DX12 overlay (VISE Menu draws on the external D3D11
    // overlay). A loaded ViceHook overlay plugin keeps the shared hook instead,
    // so Kerosene does not go invisible on Bogdy or VODKA.
    FrameGenCompatMode frame_gen_compat = FrameGenCompatMode::automatic;
    // `game_input_fallback` = auto | on | off. auto skips the title GameInput
    // snapshot when native_input.dll is loaded. off never calls GameInputCreate.
    GameInputFallbackMode game_input_fallback = GameInputFallbackMode::automatic;
    // Set false in vise.ini to disable hooking xgameruntime.dll story-save blobs
    // (workaround for runners whose save subsystem rejects external runtime hooks).
    bool enable_save_blob = true;
    // For debugging plugins: stop the game's own 30 s hang check (see
    // vise/game_watchdog.hpp), so a breakpoint does not end the game.
    bool stop_game_watchdog = false;
    // Built-in QoL (opt-in, off by default):
    // `hide_cursor` hides the OS mouse cursor over the game window while a
    // controller is active (XInput, SDL3, or WinMM HID) and restores it on
    // mouse or keyboard activity.
    bool hide_cursor = false;
    // `auto_skip_intro` automatically dismisses the flat startup title screen,
    // working across all controller types and keyboard even in the background.
    bool auto_skip_intro = false;
    // `skip_intro_videos` skips non-looping pre-world startup Bink videos
    // (splash logos and the 4K intro) via PE IAT interception, while leaving
    // menu backgrounds and in-world TVs/cutscenes untouched. Yields automatically
    // if the runner or another mod already intercepts Bink.
    bool skip_intro_videos = false;
    // `update_reminder` or the alias `check_updates`. When true, and the DX12
    // overlay is enabled, the core asks GitHub once whether a newer release
    // exists and may draw the bottom-right "Outdated VISE" watermark.
    // When false, no request is made and the watermark stays hidden.
    bool update_reminder = true;
    // Set false in vise.ini to skip installing the GameUI phone home/grid/item
    // hook group (so VISE coexists with mods that hook the same phone functions).
    bool game_ui_phone = true;
    // Set false in vise.ini to skip installing the GameUI text lookup hook
    // (title+0x37580D0) when coexisting with another mod hooking text lookup.
    bool game_ui_text = true;
    // Set false in vise.ini to give the first plugin pause entries their own
    // native row instead of listing them in the VISE Plugins submenu.
    bool pause_plugins_submenu = true;
    uint32_t text_label_max_overrides = text_label_default_overrides;
    uint32_t text_label_store_kib = text_label_default_store_kib;
    std::string profiles_dir = "profiles";
    std::string plugins_dir = "plugins";
    std::string scripts_dir = "scripts";
    // Opt-in loopback-only DevBridge HTTP/JSON debug daemon ([dev_bridge]).
    bool dev_bridge_enabled = false;
    uint16_t dev_bridge_port = dev_bridge_default_port;
    std::string dev_bridge_token;
    // A token was configured but refused. The bridge must not start without one.
    bool dev_bridge_token_rejected = false;
};

struct CoreConfigResult {
    bool ok = true;
    bool file_found = false;
    CoreConfig config{};
    std::string error;
};

// Trims one vise.ini line and drops its `#` or `;` comment, keeping either
// character when it is part of a "quoted value".
std::string_view strip_config_comment(std::string_view line) noexcept;
CoreConfigResult parse_core_config(std::string_view ini_text);
CoreConfigResult load_core_config_file(const std::filesystem::path& path);
void apply_dev_bridge_env_overrides(CoreConfig& config);

} // namespace vise::core
