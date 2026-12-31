#include <vicehook/main.h>
#include <vise/compat/vicehook_bridge.h>
#include <vise/compat/keyboard_poll.hpp>
#include <vise/compat/vicehook_v030.h>
#include "vh_anim_scene.hpp"
#include <vise/clothing_inventory.hpp>
#include <vise/text_labels.hpp>
#include <vise/timecycle_vars.hpp>
#include "vh_audio.hpp"
#include "vh_catalog.hpp"
#include "vh_vehicle_parts.hpp"
#include <vise/anim_pose.hpp>
#include <vise/cash.hpp>
#include <vise/entity_pools.hpp>
#include <vise/game_ui.hpp>
#include <vise/object_spawn.hpp>
#include <vise/ped_spawn.hpp>
#include <vise/vehicle_create.hpp>
#include <vise/vehicle_cosmetics_natives.hpp>
#include <vise/vehicle_handling_natives.hpp>
#include <vise_natives.hpp>
#include <vise_story.hpp>

#include "compat_overlay.hpp"
#include "vicehook_flow.hpp"
#include "vicehook_keys.hpp"
#include "vicehook_pad.hpp"
#include "vicehook_raster.hpp"
#if !defined(_WIN32) || defined(PENGVIN_NATIVE)
#include "vicehook_platform.hpp" // PengVIn port
#endif

#include <algorithm>
#include <array>
#include <atomic>
#include <cerrno>
#include <charconv>
#include <chrono>
#include <cmath>
#include <cstddef>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <cwchar>
#include <deque>
#include <filesystem>
#include <fstream>
#include <limits>
#include <memory>
#include <system_error>
#include <mutex>
#include <string>
#include <string_view>
#include <unordered_map>
#include <unordered_set>
#include <utility>
#include <vector>

#if defined(_WIN32) && !defined(PENGVIN_NATIVE)
#  include <tlhelp32.h>
#  include <wincodec.h>
#  include <wrl/client.h>
#endif
#if defined(_MSC_VER)
#  include <intrin.h>
#endif

namespace {

constexpr uint32_t kCompatHookVersion = 0x002600u;
constexpr uint32_t kStoryBuild = 1794606036u;
constexpr uint32_t kWalletPathset = 0x96F2DE61u;
constexpr int64_t kStoryCashDelta = 250000;
constexpr size_t kMaxPhoneApps = 6u;
constexpr size_t kMaxWatchersPerNative = 4u;

void extended_tick() noexcept;
void extended_cleanup(HMODULE owner) noexcept;
void platform_hooks_cleanup(HMODULE owner) noexcept;
void platform_hooks_shutdown() noexcept;
int platform_hook_feature(const char* name) noexcept;
void forget_marker_colour(int id) noexcept;
int extended_feature(const char* name) noexcept;
int game_picture_texture(const char* name);
int extended030_feature(const char* name) noexcept;
int wave3_feature(const char* name) noexcept;
void wave3_tick() noexcept;
void wave3_cleanup(HMODULE owner) noexcept;
int vh0340_feature(const char* name) noexcept;
void vh0340_tick(double dt_seconds) noexcept;
void vh0340_dispatch_captures_on_tick() noexcept;
void vh0340_cleanup(HMODULE owner) noexcept;
void vh0340_shutdown() noexcept;
int vh_parity_feature(const char* name) noexcept;
void vh_parity_tick() noexcept;
void gravity_tick() noexcept;
int vh0380_feature(const char* name) noexcept;
void gravity_drop(HMODULE module, bool all) noexcept;
std::atomic<uint64_t> g_hook_keys_passed{0u}; // passHookKeys: until this tick count
void vh_parity_cleanup(HMODULE owner) noexcept;
void vh_parity_shutdown() noexcept;
void vh_parity_on_layer_freed(int layer) noexcept;
void vh_parity_note_outfit_applied(Ped ped) noexcept;
void vh0340_sync_pad_suppress_mask(bool nav_active) noexcept;
void vh0340_rotate_pad_holds(bool nav_active) noexcept;
bool input_owner_blocks_module(HMODULE mod) noexcept;
uint32_t input_owner_top_block() noexcept;
bool layer_recording_active() noexcept;
void layer_auto_end() noexcept;
bool layer_record_rect(float x, float y, float w, float h, uint32_t rgba) noexcept;
bool layer_record_text(std::string_view utf8, float x, float y, float size_fraction,
                       uint32_t rgba, int32_t align, int32_t font) noexcept;
bool layer_record_image(uint32_t texture_id, float x, float y, float w, float h,
                        uint32_t rgba, int frame, bool additive) noexcept;
bool layer_record_image_part(uint32_t texture_id, float sx, float sy, float sw, float sh,
                             float x, float y, float w, float h, uint32_t rgba,
                             bool sdf, float spread) noexcept;
bool layer_record_polygon(const float* xy, int count, uint32_t rgba) noexcept;
bool layer_record_line(float x1, float y1, float x2, float y2, float width, uint32_t rgba) noexcept;
bool layer_record_mask(const uint8_t* alpha, int w, int h, bool end) noexcept;
void phone_screen_render_tick() noexcept;

struct NativeStage {
    uint64_t hash = 0u;
    uint32_t arg_count = 0u;
    std::array<uint64_t, VISE_NATIVE_MAX_ARGS> args{};
    std::array<uint64_t, 16> returns{};
};

thread_local NativeStage g_tls_stage{};
thread_local bool g_in_plugin_callback = false;
thread_local HMODULE g_callback_owner = nullptr;
thread_local bool g_in_on_load = false;
thread_local bool g_in_unload_handler = false;
thread_local bool g_in_native_watcher = false;

// In-flight nativeWatch callbacks. before_unload unbinds, then waits for this to hit 0
// before the host unmaps the plugin.
std::atomic<uint32_t> watch_calls_in_flight{0u};

struct UnloadHandlerRecord {
    HMODULE module = nullptr;
    void (*handler)(void) = nullptr;
};

struct NativeWatchSlot {
    NativeWatcher fn = nullptr;
    HMODULE owner = nullptr;
};

struct NativeWatchEntry {
    uint64_t id = 0u;
    std::array<NativeWatchSlot, kMaxWatchersPerNative> slots{};
    size_t count = 0u;
};

struct PhoneAppRecord {
    uint32_t vh_id = 0u;
    uint32_t vise_id = 0u;
    uint64_t icon = 0u;
    int shown = 0;
    uint64_t last_fill_gen = 0u;
    bool last_open = false;
    HMODULE owner = nullptr;
    bool badge = false;
    bool badge_dirty = false;
};

struct MapMarkerRecord {
    int id = 0;
    bool following = false;
    Entity entity{};
    HMODULE owner = nullptr;
};

struct ScriptRecord {
    HMODULE module = nullptr;
    void (*entry)(void) = nullptr;
    vise_handle_t fiber_handle{};
    bool pending_spawn = true;
    bool unregister_requested = false;
    // Set after register_script fails so bridge_tick does not retry every frame.
    bool spawn_refused = false;
    void* running_fiber = nullptr;
};

struct KeyEvent {
    uint32_t vk;
    int32_t down;
    uint32_t modifiers;
};

struct ViceHookRuntime {
    std::mutex mutex;
    std::recursive_mutex key_dispatch_mutex;
    const vise_host_api_v1* host = nullptr;
    HANDLE process_token = nullptr;
    void* hinted_image = nullptr;
    uint64_t hinted_image_size = 0;
    uint32_t hinted_timestamp = 0;
    vise_handle_t tick_handle{};
    vise_handle_t hud_handle{};
    vise_handle_t key_handle{};
    vise_compat_native_exists_fn native_exists_fn = nullptr;
    void* native_exists_ctx = nullptr;
    std::vector<std::unique_ptr<ScriptRecord>> scripts;
    std::vector<KeyboardHandler> key_handlers;
    std::array<KeyEvent, 256> key_events{};
    size_t key_event_count = 0;
    std::vector<std::string> queued_notifications;
    std::array<bool, 256> key_down_state{};
    std::array<std::atomic<bool>, 256> live_key_snapshot{};
    std::atomic<uint64_t> last_tick_ms{0u};
    std::atomic<uint64_t> last_key_query_ms{0u};
    std::atomic<bool> fg_in_front{false};
    std::atomic<bool> in_view_snapshot{false};
    std::atomic<bool> pad_holds_enabled{true};
    std::shared_future<vise::compat::PartCatalog> parts;
    WORD pad_keys = 0;
    std::atomic<uint32_t> input_block_flags{0u};
    std::atomic<bool> pad_nav_suppressed{false};
    // Release-stored after the flag / blocked-key bit, so a reader that acquires
    // this timestamp also sees that write. Not cleared on the tick: a stalled
    // tick must expire through the 500 ms check, not wipe a call that just landed.
    std::atomic<uint64_t> keyboard_block_armed_ms{0u};
    std::array<std::atomic_bool, 256> blocked_keys{};
    std::array<int, VH_KEY_COUNT> hook_keys{0, VK_SCROLL};
    bool perf_log = false;
    std::chrono::steady_clock::time_point perf_since{};
    std::chrono::nanoseconds perf_ticks{};
    unsigned perf_frames = 0;
    bool reload_queued = false;
    bool reloading = false;
    vise_vh_compat_services_v1 services{};
    std::atomic<bool> live_game{false};
    std::atomic<bool> wndproc_key_seen{false};
    std::atomic<bool> bridge_hud_seen{false};
    bool raster_had_content = false;
    std::chrono::steady_clock::time_point raster_retry{};
    uint64_t last_kbd_fallback_ms = 0u;
    std::string layer;
    std::string log_path;
    std::string patterns;
    std::vector<std::pair<std::string, uint32_t>> plugins;
    vise::compat::ViceHookFlow flow{};
    vise::compat::CompatOverlayState overlay{};
    // ViceHook's own way of painting the overlay, used when the host can show a full-viewport picture.
    vise::compat::ViceHookRaster raster{};
    HWND reported_window_owner = nullptr;
    std::filesystem::path self_dir;
    bool canonical_name = false;
    std::atomic<float> viewport_w{0.0f};
    std::atomic<float> viewport_h{0.0f};
    std::atomic<DWORD> script_thread_id{0u};
    std::vector<UnloadHandlerRecord> unload_handlers;
    std::vector<NativeWatchEntry> native_watchers;
    std::vector<PhoneAppRecord> phone_apps;
    std::vector<MapMarkerRecord> map_markers;
    std::vector<int> pending_blip_removals;
    std::vector<uint32_t> pending_phone_removals;
    bool flow_stopped_while_ticking = false;
    bool logged_flow_toggle_unsupported = false;
    bool logged_native_watch_refused = false;
};

ViceHookRuntime& runtime() noexcept
{
    static ViceHookRuntime instance;
    return instance;
}

int copy_text(std::string_view text, char* out, int cap) noexcept
{
    if (out && cap > 0) {
        const auto count = std::min(text.size(), static_cast<size_t>(cap - 1));
        if (count)
            std::memmove(out, text.data(), count);
        out[count] = '\0';
    }
    return static_cast<int>(text.size());
}

int copy_utf8(std::string_view text, char* out, int cap) noexcept
{
    if (out && cap > 0) {
        size_t count = std::min(text.size(), static_cast<size_t>(cap - 1));
        if (count < text.size()) {
            while (count > 0 && (static_cast<unsigned char>(text[count]) & 0xC0u) == 0x80u)
                --count;
        }
        if (count)
            std::memmove(out, text.data(), count);
        out[count] = '\0';
    }
    return static_cast<int>(text.size());
}

void log_to_host(vise_log_level_t level, std::string_view text) noexcept;
void dispatch_key(uint32_t vk, int32_t down, uint32_t modifiers) noexcept;
void poll_keyboard_fallback(ViceHookRuntime& rt, const std::array<bool, 256>& seen_wndproc,
                            bool full_scan) noexcept;
void unbind_owned_native_watches(ViceHookRuntime& rt, HMODULE module, bool all_modules) noexcept;
void wait_watch_calls_idle() noexcept;
void update_following_markers(ViceHookRuntime& rt) noexcept;
void drain_pending_removals(ViceHookRuntime& rt) noexcept;
void refresh_phone_apps_shown(ViceHookRuntime& rt) noexcept;
void cleanup_module_resources(ViceHookRuntime& rt, HMODULE module, bool all_modules, bool watches_already_unbound = false) noexcept;
void run_unload_handlers(std::vector<UnloadHandlerRecord>& handlers) noexcept;

void poll_pad_keys(ViceHookRuntime& rt) noexcept
{
    VhPad pad{};
    (void)vise::compat::read_vicehook_pad(pad);
    struct PadKey {
        WORD bit;
        DWORD vk;
    };
    constexpr PadKey mapping[]{
        {0x0001, VK_GAMEPAD_DPAD_UP}, {0x0002, VK_GAMEPAD_DPAD_DOWN},
        {0x0004, VK_GAMEPAD_DPAD_LEFT}, {0x0008, VK_GAMEPAD_DPAD_RIGHT},
        {0x0010, VK_GAMEPAD_MENU}, {0x0020, VK_GAMEPAD_VIEW},
        {0x0040, VK_GAMEPAD_LEFT_THUMBSTICK_BUTTON}, {0x0080, VK_GAMEPAD_RIGHT_THUMBSTICK_BUTTON},
        {0x0100, VK_GAMEPAD_LEFT_SHOULDER}, {0x0200, VK_GAMEPAD_RIGHT_SHOULDER},
        {0x0400, VK_GAMEPAD_LEFT_TRIGGER}, {0x0800, VK_GAMEPAD_RIGHT_TRIGGER},
        {0x1000, VK_GAMEPAD_A}, {0x2000, VK_GAMEPAD_B},
        {0x4000, VK_GAMEPAD_X}, {0x8000, VK_GAMEPAD_Y},
    };
    WORD keys = pad.buttons & 0xF3FF;
    if (pad.leftTrigger > 30)
        keys |= 0x0400;
    if (pad.rightTrigger > 30)
        keys |= 0x0800;
    const WORD changed = keys ^ rt.pad_keys;
    rt.pad_keys = keys;
    for (const auto& [bit, vk] : mapping) {
        if (changed & bit)
            dispatch_key(vk, (keys & bit) != 0, VISE_KEY_MOD_NONE);
    }
}

bool valid_hook_key(int vk) noexcept
{
    return vk == 0 || vk == VK_CANCEL || (vk > VK_XBUTTON2 && vk < 255 &&
                       (vk < VK_GAMEPAD_A || vk > VK_GAMEPAD_RIGHT_THUMBSTICK_LEFT));
}

bool on_script_fiber(const ViceHookRuntime& rt) noexcept
{
    if (g_in_on_load || g_in_native_watcher || !IsThreadAFiber())
        return false;
    return std::ranges::any_of(rt.scripts, [](const auto& script) {
        return !script->unregister_requested && script->running_fiber == GetCurrentFiber();
    });
}

bool on_script_context(const ViceHookRuntime& rt) noexcept
{
    if (g_in_on_load || g_in_native_watcher || !rt.host)
        return false;
    return on_script_fiber(rt) || g_in_unload_handler || g_in_plugin_callback;
}

HMODULE module_from_address(const void* address) noexcept
{
#if !defined(_WIN32) || defined(PENGVIN_NATIVE)
    return vise::compat::vh_platform::module_from_address(address);
#else
    HMODULE mod = nullptr;
    if (address &&
        GetModuleHandleExW(GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS |
                               GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
                           reinterpret_cast<LPCWSTR>(address), &mod)) {
        return mod;
    }
    return nullptr;
#endif
}

HMODULE current_script_module(const ViceHookRuntime& rt, const void* return_address) noexcept
{
    if (g_in_plugin_callback)
        return g_callback_owner;
    if (IsThreadAFiber()) {
        const void* fiber = GetCurrentFiber();
        for (const auto& script : rt.scripts) {
            if (!script->unregister_requested && script->running_fiber == fiber)
                return script->module;
        }
    }
    return module_from_address(return_address);
}

const vise_host_api_v1* game_host() noexcept
{
    if (g_in_on_load || g_in_native_watcher)
        return nullptr;
    auto& rt = runtime();
    std::scoped_lock lock(rt.mutex);
    return rt.host;
}

uint32_t f32_to_bits(float value) noexcept
{
    uint32_t bits = 0u;
    std::memcpy(&bits, &value, sizeof(bits));
    return bits;
}

uint64_t pack_vec3_xy(Vector3 pos) noexcept
{
    return static_cast<uint64_t>(f32_to_bits(pos.x)) |
           (static_cast<uint64_t>(f32_to_bits(pos.y)) << 32u);
}

uint64_t pack_vec3_z(Vector3 pos) noexcept
{
    return static_cast<uint64_t>(f32_to_bits(pos.z));
}

bool is_live_game_session() noexcept
{
    auto& rt = runtime();
    std::scoped_lock lock(rt.mutex);
    return rt.services.live_game != 0u;
}

bool ensure_model_loaded_live(const vise_host_api_v1* host, uint64_t model_key) noexcept
{
    if (!host || !host->invoke_native || model_key == 0u)
        return false;

    const auto check_loaded = [host, model_key](bool& out_missing) noexcept -> bool {
        out_missing = false;
        vise_native_ctx_v1 call{};
        call.size = sizeof(call);
        call.arg_count = 1u;
        call.args[0] = model_key;
        const vise_status_t st =
            host->invoke_native(host->ctx, vise::natives::STREAMING::HAS_MODEL_LOADED, &call);
        if (st == VISE_ERR_NOT_FOUND) {
            out_missing = true;
            return false;
        }
        return st == VISE_OK && call.return_count >= 1u && call.returns[0] != 0u;
    };

    bool missing = false;
    if (check_loaded(missing))
        return true;
    if (missing)
        return true;

    vise_native_ctx_v1 req{};
    req.size = sizeof(req);
    req.arg_count = 1u;
    req.args[0] = model_key;
    (void)host->invoke_native(host->ctx, vise::natives::STREAMING::REQUEST_MODEL, &req);

    const auto deadline = std::chrono::steady_clock::now() + std::chrono::milliseconds(2000);
    for (int attempt = 0; attempt < 200; ++attempt) {
        scriptWait(0);
        if (check_loaded(missing))
            return true;
        if (missing)
            return true;
        if (std::chrono::steady_clock::now() >= deadline)
            break;
    }
    return false;
}

bool is_extended_vk(uint32_t vk) noexcept
{
#if defined(_WIN32) || defined(VISE_VH_PENGVIN)
    switch (vk) {
    case VK_INSERT:
    case VK_DELETE:
    case VK_HOME:
    case VK_END:
    case VK_PRIOR:
    case VK_NEXT:
    case VK_LEFT:
    case VK_UP:
    case VK_RIGHT:
    case VK_DOWN:
    case VK_DIVIDE:
    case VK_RCONTROL:
    case VK_RMENU:
    case VK_NUMLOCK:
        return true;
    default:
        return false;
    }
#else
    (void)vk;
    return false;
#endif
}

void VISE_CALL script_fiber_trampoline(void* user) noexcept
{
    auto* record = static_cast<ScriptRecord*>(user);
    if (!record || !record->entry)
        return;
    {
        std::scoped_lock lock(runtime().mutex);
        record->running_fiber = GetCurrentFiber();
    }
    record->entry();
    {
        std::scoped_lock lock(runtime().mutex);
        record->running_fiber = nullptr;
    }
}

bool has_layer_services(const vise_vh_compat_services_v1& services) noexcept
{
    constexpr uint32_t kLayerEnd =
        static_cast<uint32_t>(offsetof(vise_vh_compat_services_v1, layer_draw) + sizeof(services.layer_draw));
    return services.size >= kLayerEnd && services.layer_update && services.layer_draw;
}

int raster_sink(void* /*ctx*/, const uint8_t* rgba, uint32_t width, uint32_t height)
{
    auto& rt = runtime();
    decltype(rt.services.layer_update) update = nullptr;
    void* ctx = nullptr;
    {
        std::scoped_lock lock(rt.mutex);
        if (!has_layer_services(rt.services))
            return 0;
        update = rt.services.layer_update;
        ctx = rt.services.ctx;
    }
    return update(ctx, rgba, width, height, width * 4u);
}

// ViceHook's notifications: bottom left, newest at the bottom, each fading out at the end.
void append_raster_toasts(const vise::compat::CompatOverlayState& overlay,
                          std::vector<vise::compat::CompatOverlayState::DrawCommand>& out)
{
    using Command = vise::compat::CompatOverlayState::DrawCommand;
    using Kind = vise::compat::CompatOverlayState::CommandKind;
    constexpr float kFadeMs = 400.0f;
    const auto toasts = overlay.active_notifications(std::chrono::steady_clock::now());
    float y = 0.86f;
    for (auto it = toasts.rbegin(); it != toasts.rend(); ++it, y -= 0.046f) {
        const auto left = static_cast<float>(it->remaining.count());
        const float fade = left < kFadeMs ? left / kFadeMs : 1.0f;
        const auto faded = [fade](uint32_t rgba) {
            return (rgba & 0xFFFFFF00u) | static_cast<uint32_t>(static_cast<float>(rgba & 0xFFu) * fade);
        };
        Command panel{};
        panel.kind = Kind::rect;
        panel.x = 0.015f;
        panel.y = y;
        panel.w = 0.30f;
        panel.h = 0.040f;
        panel.rgba = faded(0x0E1118E8u);
        Command accent = panel;
        accent.w = 0.004f;
        accent.rgba = faded(0xFF3E9AFFu);
        Command text{};
        text.kind = Kind::text;
        text.x = 0.026f;
        text.y = y + 0.009f;
        text.size_or_opacity = 0.019f;
        text.rgba = faded(0xF2F2F7FFu);
        text.text = it->text;
        for (Command* cmd : {&panel, &accent, &text}) {
            if (cmd->rgba & 0xFFu)
                out.push_back(std::move(*cmd));
        }
    }
}

void submit_raster_frame(ViceHookRuntime& rt) noexcept
{
    bool layer = false;
    bool live = false;
    {
        std::scoped_lock lock(rt.mutex);
        layer = rt.host && has_layer_services(rt.services);
        live = rt.services.live_game != 0;
    }
    if (!layer) {
        if (rt.raster.running())
            rt.raster.stop();
        rt.raster_had_content = false;
        return;
    }
    try {
        auto frame = rt.overlay.snapshot_resolved();
        append_raster_toasts(rt.overlay, frame);
        const bool has_content = !frame.empty();
        if (!rt.raster.running()) {
            // start() waits for COM/D2D initialization. An empty overlay
            // must never start or retry it on the script thread.
            if (!has_content && !rt.raster.has_texture_requests())
                return;
            const auto now = std::chrono::steady_clock::now();
            if (now < rt.raster_retry)
                return;
            if (!rt.raster.start(&raster_sink, nullptr, live ? &GetForegroundWindow : nullptr)) {
                rt.raster_retry = now + std::chrono::seconds(1);
                return; // keep the host draw API fallback
            }
            const float w = rt.viewport_w.load(std::memory_order_acquire);
            const float h = rt.viewport_h.load(std::memory_order_acquire);
            if (w >= 1 && h >= 1 && w <= 8192 && h <= 8192 && w * h <= 40.0f * 1024 * 1024)
                rt.raster.set_viewport(static_cast<uint32_t>(w), static_cast<uint32_t>(h));
        }
        const HWND owner = rt.raster.window_owner();
        if (owner && owner != rt.reported_window_owner) {
            char message[160]{};
            std::snprintf(message, sizeof(message),
                          "[ViceHook] overlay: ready on ViceHookOverlay over %p (no recent DX12 HUD callback)",
                          static_cast<void*>(owner));
            log_to_host(VISE_LOG_INFO, message);
            rt.reported_window_owner = owner;
        }
        if (!has_content && !rt.raster_had_content)
            return;
        rt.raster_had_content = has_content;
        rt.raster.submit(std::move(frame));
    } catch (...) {
    }
}

void format_module_basename(HMODULE module, char* out, int cap) noexcept
{
    if (out == nullptr || cap <= 0)
        return;
    out[0] = '\0';
#ifdef VISE_VH_PENGVIN
    std::string base;
    try {
        if (module != nullptr)
            base = vise::compat::vh_platform::module_path(module).filename().string();
    } catch (...) {
        base.clear();
    }
    std::snprintf(out, static_cast<std::size_t>(cap), "%s", base.empty() ? "unknown" : base.c_str());
#else
    wchar_t wide[MAX_PATH]{};
    const wchar_t* base = L"unknown";
    const DWORD length = module != nullptr
        ? GetModuleFileNameW(module, wide, static_cast<DWORD>(std::size(wide)))
        : 0u;
    if (length > 0u && length < std::size(wide)) {
        base = wide;
        for (const wchar_t* cursor = wide; *cursor != L'\0'; ++cursor) {
            if (*cursor == L'\\' || *cursor == L'/')
                base = cursor + 1;
        }
        if (*base == L'\0')
            base = L"unknown";
    }
    const int wrote = WideCharToMultiByte(CP_UTF8, 0, base, -1, out, cap, nullptr, nullptr);
    if (wrote <= 0)
        std::snprintf(out, static_cast<std::size_t>(cap), "unknown");
#endif
}

void VISE_CALL bridge_tick(void* /*user*/, double dt_seconds) noexcept
{
    auto& rt = runtime();
    rt.script_thread_id.store(GetCurrentThreadId(), std::memory_order_release);
    rt.last_tick_ms.store(GetTickCount64(), std::memory_order_release);
    const auto started = std::chrono::steady_clock::now();
    vh_parity_tick(); // Queue phone and outfit events before extended_tick dispatches them.
    extended_tick();
    wave3_tick();
    gravity_tick();
    vh0340_tick(dt_seconds);
    phone_screen_render_tick();
    const auto extended_done = std::chrono::steady_clock::now();
    rt.overlay.commit_frame();
    submit_raster_frame(rt);
    vh0340_dispatch_captures_on_tick();
    const auto raster_done = std::chrono::steady_clock::now();
    const uint32_t prev_block = rt.input_block_flags.exchange(0u, std::memory_order_acq_rel);
    for (auto& key : rt.blocked_keys)
        key.store(false, std::memory_order_relaxed);
    const uint32_t owner_block = input_owner_top_block();
    if (owner_block != 0u)
        blockGameInput(owner_block);
    // Keep xinput pad suppression continuous while a script, input owner, or
    // holdGamePad re-arms each frame; dropping it before fibers run would
    // flicker XInputGetStateEx every frame and trigger false button edges.
    const bool nav_still_active = ((prev_block | owner_block) & VH_BLOCK_PAD_NAV) != 0u;
    if (!nav_still_active)
        rt.pad_nav_suppressed.store(false, std::memory_order_release);
    vh0340_rotate_pad_holds(nav_still_active);

    const vise_host_api_v1* host = nullptr;
    vise_vh_compat_services_v1 services{};
    std::vector<std::unique_ptr<ScriptRecord>> to_cancel;
    std::array<KeyEvent, 256> keys;
    size_t key_count = 0;
    bool poll_pad = false;
    enum class KbdFallbackMode : uint8_t { none, held_only, full };
    KbdFallbackMode kbd_fallback_mode = KbdFallbackMode::none;
    std::vector<std::string> notifications;
    std::vector<std::string> spawn_notes;
    // Query window focus outside rt.mutex so Win32 calls never stall other threads.
    const bool live_hint = rt.live_game.load(std::memory_order_acquire);
    // A DLL can also call keyIsDown without registering a script. Keep
    // those snapshots current while queried, without polling every device
    // for an otherwise unused bridge.
    bool sample_keys = false;
    bool need_view = false;
    if (live_hint) {
        const auto query = rt.last_key_query_ms.load(std::memory_order_acquire);
        std::scoped_lock lock(rt.mutex);
        sample_keys = !rt.scripts.empty() || !rt.key_handlers.empty() || !rt.plugins.empty() ||
                      (query != 0u && GetTickCount64() - query < 500u);
        need_view = sample_keys || rt.key_event_count != 0u || !rt.queued_notifications.empty();
    }
    const bool in_view = !live_hint || (need_view && gameInView() != FALSE);
    bool fg_in_front = !live_hint;
    if (sample_keys) {
#ifdef VISE_VH_PENGVIN
        fg_in_front = in_view;
#else
        const HWND fg = GetForegroundWindow();
        DWORD fg_pid = 0u;
        fg_in_front = (fg != nullptr && GetWindowThreadProcessId(fg, &fg_pid) &&
                       fg_pid == GetCurrentProcessId());
#endif
    }
    rt.fg_in_front.store(fg_in_front, std::memory_order_release);
    rt.in_view_snapshot.store(in_view && (!live_hint || sample_keys), std::memory_order_release);
    {
        std::scoped_lock lock(rt.mutex);
        host = rt.host;
        if (!host)
            return;
        services = rt.services;
        if (services.live_game && in_view) {
            key_count = rt.key_event_count;
            std::copy_n(rt.key_events.begin(), key_count, keys.begin());
            notifications.swap(rt.queued_notifications);
            poll_pad = !rt.key_handlers.empty();
            if (poll_pad) {
                const uint64_t now_ms = GetTickCount64();
                const uint64_t armed = rt.keyboard_block_armed_ms.load(std::memory_order_acquire);
                const bool kbd_block_active = (armed != 0u) && (now_ms - armed < 500u);
                if (kbd_block_active) {
                    // Text guards (e.g. Kerosene search) eat WM_KEY*/WM_CHAR while armed.
                    kbd_fallback_mode = KbdFallbackMode::full;
                } else {
                    bool any_down = false;
                    for (bool down : rt.key_down_state) {
                        if (down) {
                            any_down = true;
                            break;
                        }
                    }
                    if (rt.wndproc_key_seen.load(std::memory_order_acquire)) {
                        kbd_fallback_mode = any_down ? KbdFallbackMode::held_only : KbdFallbackMode::none;
                    } else {
                        const uint64_t interval_ms =
                            rt.bridge_hud_seen.load(std::memory_order_acquire) ? 50u : 33u;
                        if (rt.last_kbd_fallback_ms == 0u ||
                            now_ms - rt.last_kbd_fallback_ms >= interval_ms) {
                            rt.last_kbd_fallback_ms = now_ms;
                            kbd_fallback_mode = KbdFallbackMode::full;
                        } else if (any_down) {
                            kbd_fallback_mode = KbdFallbackMode::held_only;
                        }
                    }
                }
            }
        } else if (!services.live_game || need_view) {
            rt.pad_keys = 0;
            if (services.live_game) {
                rt.key_down_state.fill(false);
            }
        }
        // Skipping focus checks is not a focus loss. Keep held keys and
        // any events queued after the first lock for the next tick.
        if (!services.live_game || need_view)
            rt.key_event_count = 0;

        for (auto it = rt.scripts.begin(); it != rt.scripts.end();) {
            auto& rec = *it;
            if (rec->unregister_requested) {
                to_cancel.push_back(std::move(rec));
                it = rt.scripts.erase(it);
            } else {
                if (rec->pending_spawn && !rec->spawn_refused && rec->entry &&
                    host->register_script) {
                    vise_handle_t handle{};
                    const vise_status_t status = host->register_script(
                        host->ctx, &script_fiber_trampoline, rec.get(), &handle);
                    if (status == VISE_OK) {
                        rec->fiber_handle = handle;
                        rec->pending_spawn = false;
                    } else {
                        rec->spawn_refused = true;
                        char module_name[256]{};
                        format_module_basename(rec->module, module_name, 256);
                        std::uintptr_t entry_bits = 0;
                        static_assert(sizeof(rec->entry) <= sizeof(entry_bits));
                        std::memcpy(&entry_bits, &rec->entry, sizeof(rec->entry));
                        const char* reason = vise_status_name(status);
                        char line[512];
                        const int wrote = std::snprintf(
                            line, sizeof(line),
                            "[ViceHook] scriptRegister failed for %s entry 0x%llx: %s%s",
                            module_name,
                            static_cast<unsigned long long>(entry_bits),
                            reason != nullptr ? reason : "unknown",
                            status == VISE_ERR_OUT_OF_MEMORY ? " (fiber pool full)" : "");
                        if (wrote > 0) {
                            try {
                                spawn_notes.emplace_back(line);
                            } catch (...) {
                            }
                        }
                    }
                }
                ++it;
            }
        }
    }

    for (const auto& line : spawn_notes)
        log_to_host(VISE_LOG_WARN, line);

    for (const auto& record : to_cancel) {
        if (host->unregister_script && vise_handle_valid(record->fiber_handle))
            (void)host->unregister_script(host->ctx, record->fiber_handle);
    }
    const auto scripts_done = std::chrono::steady_clock::now();
    std::array<bool, 256> seen_wndproc{};
    for (size_t i = 0; i < key_count; ++i) {
        if (keys[i].vk < seen_wndproc.size())
            seen_wndproc[keys[i].vk] = true;
        dispatch_key(keys[i].vk, keys[i].down, keys[i].modifiers);
    }
    if (kbd_fallback_mode != KbdFallbackMode::none)
        poll_keyboard_fallback(rt, seen_wndproc, kbd_fallback_mode == KbdFallbackMode::full);
    const auto keyboard_done = std::chrono::steady_clock::now();
    if (poll_pad)
        poll_pad_keys(rt);
    const auto padkeys_done = std::chrono::steady_clock::now();
    auto livekeys_done = padkeys_done;
    // Refresh live per-frame keyIsDown snapshot (keyboard + mouse + gamepad).
    if (sample_keys) {
        std::array<bool, 256> live_keys{};
        if (fg_in_front)
            vise::compat::live_vicehook_keys(live_keys);
        for (int vk = 1; vk <= 254; ++vk) {
            if (vk >= VK_GAMEPAD_A && vk <= VK_GAMEPAD_RIGHT_THUMBSTICK_LEFT)
                continue;
            const bool down = live_keys[static_cast<size_t>(vk)];
            rt.live_key_snapshot[static_cast<size_t>(vk)].store(down, std::memory_order_relaxed);
        }
        livekeys_done = std::chrono::steady_clock::now();
        VhPad pad{};
        const bool has_pad = in_view && vise::compat::read_vicehook_pad(pad);
        const WORD pkeys = has_pad ? static_cast<WORD>((pad.buttons & 0xF3FFu) |
                                                       (pad.leftTrigger > 30 ? 0x0400u : 0u) |
                                                       (pad.rightTrigger > 30 ? 0x0800u : 0u))
                                   : 0u;
        struct PadSnap { WORD bit; int vk; };
        constexpr PadSnap pad_map[]{
            {0x0001u, VK_GAMEPAD_DPAD_UP}, {0x0002u, VK_GAMEPAD_DPAD_DOWN},
            {0x0004u, VK_GAMEPAD_DPAD_LEFT}, {0x0008u, VK_GAMEPAD_DPAD_RIGHT},
            {0x0010u, VK_GAMEPAD_MENU}, {0x0020u, VK_GAMEPAD_VIEW},
            {0x0040u, VK_GAMEPAD_LEFT_THUMBSTICK_BUTTON}, {0x0080u, VK_GAMEPAD_RIGHT_THUMBSTICK_BUTTON},
            {0x0100u, VK_GAMEPAD_LEFT_SHOULDER}, {0x0200u, VK_GAMEPAD_RIGHT_SHOULDER},
            {0x0400u, VK_GAMEPAD_LEFT_TRIGGER}, {0x0800u, VK_GAMEPAD_RIGHT_TRIGGER},
            {0x1000u, VK_GAMEPAD_A}, {0x2000u, VK_GAMEPAD_B},
            {0x4000u, VK_GAMEPAD_X}, {0x8000u, VK_GAMEPAD_Y},
        };
        for (const auto& [bit, pvk] : pad_map) {
            rt.live_key_snapshot[static_cast<size_t>(pvk)].store((pkeys & bit) != 0u, std::memory_order_relaxed);
        }
    } else if (!live_hint) {
        std::array<bool, 256> kcopy{};
        {
            std::scoped_lock lock(rt.mutex);
            kcopy = rt.key_down_state;
        }
        for (size_t vk = 1u; vk <= 254u; ++vk)
            rt.live_key_snapshot[vk].store(kcopy[vk], std::memory_order_relaxed);
    }
    const auto pad_done = std::chrono::steady_clock::now();
    for (const auto& notification : notifications)
        rt.overlay.push_notification(notification);

    try {
        rt.flow.tick(*host, services);
    } catch (...) {
        rt.flow.stop(*host);
        log_to_host(VISE_LOG_ERROR, "[ViceHook] mission replay update failed");
    }

    drain_pending_removals(rt);
    update_following_markers(rt);
    refresh_phone_apps_shown(rt);

    const auto finished = std::chrono::steady_clock::now();
    if (finished - started >= std::chrono::milliseconds(12)) {
        static thread_local std::chrono::steady_clock::time_point last_report{};
        if (finished - last_report >= std::chrono::seconds(5)) {
            last_report = finished;
            const auto us = [](auto delta) {
                return std::chrono::duration<double, std::micro>(delta).count();
            };
            char detail[256]{};
            std::snprintf(detail, sizeof(detail),
                          "[ViceHook] slow tick (us) extended %.0f raster %.0f focus/scripts %.0f "
                          "keyboard %.0f pad %.0f (keys of it %.0f, live keys %.0f) flow/HUD %.0f",
                          us(extended_done - started), us(raster_done - extended_done),
                          us(scripts_done - raster_done), us(keyboard_done - scripts_done),
                          us(pad_done - keyboard_done), us(padkeys_done - keyboard_done),
                          us(livekeys_done - padkeys_done), us(finished - pad_done));
            log_to_host(VISE_LOG_WARN, detail);
        }
    }
    char report[128]{};
    {
        std::scoped_lock lock(rt.mutex);
        if (rt.perf_log) {
            const auto now = std::chrono::steady_clock::now();
            rt.perf_ticks += now - started;
            ++rt.perf_frames;
            if (now - rt.perf_since >= std::chrono::seconds(10)) {
                const double micros = std::chrono::duration<double, std::micro>(rt.perf_ticks).count();
                std::snprintf(report, sizeof(report), "[ViceHook] bridge tick %.1f us/frame (%u frames)",
                              micros / rt.perf_frames, rt.perf_frames);
                rt.perf_since = now;
                rt.perf_ticks = {};
                rt.perf_frames = 0;
            }
        }
    }
    log_to_host(VISE_LOG_INFO, report);
}

void VISE_CALL bridge_hud(void* /*user*/, const vise_draw_api_v1* draw) noexcept
{
    auto& rt = runtime();
    if (!rt.bridge_hud_seen.load(std::memory_order_relaxed))
        rt.bridge_hud_seen.store(true, std::memory_order_release);
    if (draw && draw->size >= sizeof(vise_draw_api_v1) &&
        std::isfinite(draw->viewport_width) && std::isfinite(draw->viewport_height) &&
        draw->viewport_width >= 1.0f && draw->viewport_height >= 1.0f) {
        rt.viewport_w.store(draw->viewport_width, std::memory_order_release);
        rt.viewport_h.store(draw->viewport_height, std::memory_order_release);
    }
#ifdef VISE_VH_PENGVIN
    vise::compat::vh_platform::note_hud_text_metrics(draw); // PengVIn port: text widths in the drawn font
#endif
    if (rt.raster.running() && draw && draw->size >= sizeof(vise_draw_api_v1)) {
        const float vw = draw->viewport_width;
        const float vh = draw->viewport_height;
        if (vw >= 1.0f && vh >= 1.0f && vw <= 8192.0f && vh <= 8192.0f && vw * vh <= 40.0f * 1024 * 1024) {
            rt.raster.set_viewport(static_cast<uint32_t>(vw), static_cast<uint32_t>(vh));
            decltype(rt.services.layer_draw) layer_draw = nullptr;
            void* ctx = nullptr;
            {
                std::scoped_lock lock(rt.mutex);
                if (has_layer_services(rt.services)) {
                    layer_draw = rt.services.layer_draw;
                    ctx = rt.services.ctx;
                }
            }
            if (layer_draw && !rt.raster.refused()) {
                if (!rt.raster.showing() || layer_draw(ctx, 0.0f, 0.0f, vw, vh))
                    return;
            }
        }
    }
    vise::compat::CompatOverlayState::DrawImageFn draw_image_cb = nullptr;
    void* draw_image_ctx = nullptr;
    {
        std::scoped_lock lock(rt.mutex);
        constexpr uint32_t kDrawImageEnd =
            static_cast<uint32_t>(offsetof(vise_vh_compat_services_v1, draw_image) +
                                  sizeof(rt.services.draw_image));
        if (rt.services.size >= kDrawImageEnd && rt.services.draw_image) {
            draw_image_cb = rt.services.draw_image;
            draw_image_ctx = rt.services.ctx;
        }
    }
    rt.overlay.render(draw, draw_image_cb, draw_image_ctx);
}

bool invoke_keyboard_handler(KeyboardHandler handler, DWORD key, WORD repeats, BYTE scan_code,
                             BOOL extended, BOOL alt, BOOL was_down, BOOL up)
{
#ifdef VISE_VH_PENGVIN
    return vise::compat::vh_platform::guarded_call(
        [&]() { handler(key, repeats, scan_code, extended, alt, was_down, up); });
#endif
#ifdef _MSC_VER
    __try {
#endif
        handler(key, repeats, scan_code, extended, alt, was_down, up);
        return true;
#ifdef _MSC_VER
    } __except (EXCEPTION_EXECUTE_HANDLER) {
        return false;
    }
#endif
}

void dispatch_key(uint32_t vk_code, int32_t down, uint32_t modifiers) noexcept
{
    auto& rt = runtime();
    std::scoped_lock dispatch_lock(rt.key_dispatch_mutex);
    const bool live_hint = rt.live_game.load(std::memory_order_acquire);
    const bool in_view = !live_hint || (gameInView() != FALSE);
    std::vector<KeyboardHandler> handlers;
    bool was_down = false;
    bool live = false;
    bool reload = false;
    {
        std::scoped_lock lock(rt.mutex);
        live = rt.services.live_game != 0;
        if (vk_code < rt.key_down_state.size()) {
            was_down = rt.key_down_state[vk_code];
            if (down == 0 && !was_down)
                return;
            if (down != 0 && was_down && (live || (modifiers & VISE_KEY_MOD_REPEAT) == 0u))
                return;
            rt.key_down_state[vk_code] = (down != 0);
            rt.live_key_snapshot[vk_code].store(down != 0, std::memory_order_release);
        }
        if (live && !in_view)
            return;
        if (vk_code && vk_code == static_cast<uint32_t>(rt.hook_keys[VH_KEY_RELOAD]) &&
            GetTickCount64() >= g_hook_keys_passed.load(std::memory_order_acquire)) {
            reload = down && !was_down && !(modifiers & VISE_KEY_MOD_REPEAT);
        } else {
            try {
                handlers = rt.key_handlers;
            } catch (...) {
                return;
            }
        }
    }

    if (reload)
        requestPluginReload();

    if (handlers.empty())
        return;

    const DWORD key = static_cast<DWORD>(vk_code);
    const WORD repeats = 1u;
#if defined(_WIN32) && !defined(PENGVIN_NATIVE)
    const BYTE scan_code = static_cast<BYTE>(MapVirtualKeyW(vk_code, MAPVK_VK_TO_VSC) & 0xFFu);
#elif defined(VISE_VH_PENGVIN)
    const BYTE scan_code = vise::compat::vh_platform::scan_code(vk_code);
#else
    const BYTE scan_code = 0u;
#endif
    // ViceHook 0.30.0 polls transitions and always supplies zero for extended.
    const BOOL is_extended = !live && is_extended_vk(vk_code) ? TRUE : FALSE;
    const BOOL is_with_alt = (modifiers & VISE_KEY_MOD_ALT) != 0u ? TRUE : FALSE;
    const BOOL was_down_before =
        (was_down || (!live && (modifiers & VISE_KEY_MOD_REPEAT) != 0u)) ? TRUE : FALSE;
    const BOOL is_up_now = (down == 0) ? TRUE : FALSE;

    for (auto handler : handlers) {
        if (down != 0) {
            const HMODULE owner = module_from_address(reinterpret_cast<const void*>(handler));
            if (owner && input_owner_blocks_module(owner))
                continue;
        }
        bool ok = false;
        try {
            ok = invoke_keyboard_handler(handler, key, repeats, scan_code, is_extended, is_with_alt,
                                         was_down_before, is_up_now);
        } catch (...) {
        }
        if (!ok) {
            keyboardHandlerUnregister(handler);
            log_to_host(VISE_LOG_ERROR, "[ViceHook] removed faulting keyboard handler");
        }
    }
}

void poll_keyboard_fallback(ViceHookRuntime& rt, const std::array<bool, 256>& seen_wndproc,
                            bool full_scan) noexcept
{
    using Action = vise::compat::KeyboardPollAction;
    std::array<bool, 256> previous;
    {
        std::scoped_lock lock(rt.mutex);
        previous = rt.key_down_state;
    }

    bool mods_sampled = false;
    uint32_t mods = VISE_KEY_MOD_NONE;
    const auto sample_mods = [&]() noexcept -> uint32_t {
        if (!mods_sampled) {
            if ((GetAsyncKeyState(VK_SHIFT) & 0x8000) != 0)
                mods |= VISE_KEY_MOD_SHIFT;
            if ((GetAsyncKeyState(VK_CONTROL) & 0x8000) != 0)
                mods |= VISE_KEY_MOD_CTRL;
            if ((GetAsyncKeyState(VK_MENU) & 0x8000) != 0)
                mods |= VISE_KEY_MOD_ALT;
            mods_sampled = true;
        }
        return mods;
    };

    // Only the runner's imports are masked. Sample our own user32 import
    // outside the shared lock. The controller sampler owns gamepad VKs.
    for (uint32_t vk = VK_BACK; vk <= 254u; ++vk) {
        if (vk >= VK_GAMEPAD_A && vk <= VK_GAMEPAD_RIGHT_THUMBSTICK_LEFT)
            continue;
        if (!full_scan && (!previous[vk] || seen_wndproc[vk]))
            continue;
        const bool down = (GetAsyncKeyState(static_cast<int>(vk)) & 0x8000) != 0;
        const auto edge = vise::compat::keyboard_poll(down, previous[vk], seen_wndproc[vk]);
        if (edge != Action::none)
            dispatch_key(vk, edge == Action::press, sample_mods());
    }
}

void VISE_CALL bridge_key(void*, uint32_t vk, int32_t down, uint32_t modifiers) noexcept
{
    auto& rt = runtime();
    if (!rt.wndproc_key_seen.load(std::memory_order_relaxed))
        rt.wndproc_key_seen.store(true, std::memory_order_release);
    {
        std::scoped_lock lock(rt.mutex);
        if (rt.services.live_game) {
            if (rt.key_event_count < rt.key_events.size())
                rt.key_events[rt.key_event_count++] = {vk, down, modifiers};
            return;
        }
    }
    dispatch_key(vk, down, modifiers);
}

void log_to_host(vise_log_level_t level, std::string_view text) noexcept
{
    auto& rt = runtime();
    const vise_host_api_v1* host = nullptr;
    {
        std::scoped_lock lock(rt.mutex);
        host = rt.host;
    }
    if (!host || !host->log || text.empty())
        return;
    host->log(host->ctx, level, {text.data(), text.size()});
}

int VISE_CALL take_reload()
{
    auto& rt = runtime();
    std::scoped_lock lock(rt.mutex);
    if (!rt.reload_queued || rt.reloading)
        return 0;
    rt.reload_queued = false;
    rt.reloading = true;
    return 1;
}

void VISE_CALL finish_reload()
{
    auto& rt = runtime();
    std::scoped_lock lock(rt.mutex);
    rt.reloading = false;
}

void VISE_CALL clear_plugins()
{
    auto& rt = runtime();
    std::scoped_lock lock(rt.mutex);
    rt.plugins.clear();
}

void VISE_CALL record_plugin(vise_str_view_t filename, uint32_t error)
{
    auto& rt = runtime();
    std::scoped_lock lock(rt.mutex);
    try {
        const std::string_view name(filename.data, filename.len);
        const auto item = std::ranges::find_if(rt.plugins, [name](const auto& plugin) {
            return plugin.first == name;
        });
        if (item != rt.plugins.end())
            item->second = error;
        else
            rt.plugins.emplace_back(name, error);
    } catch (...) {
    }
}

bool invoke_on_load(vise_vh_on_load_fn callback)
{
#ifdef VISE_VH_PENGVIN
    return vise::compat::vh_platform::guarded_call([&]() { callback(); });
#endif
#ifdef _MSC_VER
    __try {
#endif
        callback();
        return true;
#ifdef _MSC_VER
    } __except (EXCEPTION_EXECUTE_HANDLER) {
        return false;
    }
#endif
}

void VISE_CALL on_load(vise_vh_on_load_fn callback)
{
    if (!callback)
        return;
    g_in_on_load = true;
    bool ok = false;
    try {
        ok = invoke_on_load(callback);
    } catch (...) {
    }
    g_in_on_load = false;
    if (!ok)
        log_to_host(VISE_LOG_ERROR, "[ViceHook] ViceHookOnLoad faulted");
}

// Host-exe polls only. Plugin, native mod and VISE Menu imports are not patched,
// so they never enter this callback.
bool game_hides_polled_key(int vk) noexcept
{
    if (vk <= 0 || vk >= 256)
        return false;
    auto& rt = runtime();
    const uint64_t armed = rt.keyboard_block_armed_ms.load(std::memory_order_acquire);
    const uint32_t flags = rt.input_block_flags.load(std::memory_order_acquire);
    const bool specific = rt.blocked_keys[static_cast<size_t>(vk)].load(std::memory_order_relaxed);
    return vise::compat::vh_keyboard_hide_key(flags, specific, vise::compat::VhKeyCaller::Game, vk,
                                             GetTickCount64(), armed);
}

// SDL_GetKeyboardState is the whole map. Blank it only for VH_BLOCK_KEYBOARD,
// not for a single blockGameKey (that would hide every key from SDL).
bool game_blanks_polled_keyboard() noexcept
{
    auto& rt = runtime();
    const uint64_t armed = rt.keyboard_block_armed_ms.load(std::memory_order_acquire);
    const uint32_t flags = rt.input_block_flags.load(std::memory_order_acquire);
    return vise::compat::vh_keyboard_hide_key(flags, false, vise::compat::VhKeyCaller::Game, VK_ESCAPE,
                                             GetTickCount64(), armed);
}

std::atomic<bool> g_logged_keyboard_block{false};

void ensure_keyboard_hooks() noexcept
{
    if (!vise::compat::refresh_game_keyboard_block())
        return;
    if (g_logged_keyboard_block.exchange(true, std::memory_order_relaxed))
        return;
    log_to_host(VISE_LOG_INFO, "[ViceHook] blocking polled keyboard input from the runner");
}

int VISE_CALL key_blocked(uint32_t vk)
{
    auto& rt = runtime();
    if (vk < rt.blocked_keys.size() && game_hides_polled_key(static_cast<int>(vk)))
        return 1;
    std::scoped_lock lock(rt.mutex);
    return vk && vk == static_cast<uint32_t>(rt.hook_keys[VH_KEY_RELOAD]);
}

void VISE_CALL before_unload(void* module)
{
    if (!module)
        return;
    auto& rt = runtime();
    const auto mod = static_cast<HMODULE>(module);

    // Extract and run unload handlers for this module before ending scripts or detaching.
    std::vector<UnloadHandlerRecord> to_run;
    {
        std::scoped_lock lock(rt.mutex);
        try {
            for (auto it = rt.unload_handlers.begin(); it != rt.unload_handlers.end();) {
                if (it->module == mod) {
                    to_run.push_back(*it);
                    it = rt.unload_handlers.erase(it);
                } else {
                    ++it;
                }
            }
        } catch (...) {
        }
    }
    run_unload_handlers(to_run);
    platform_hooks_cleanup(mod);
    extended_cleanup(mod);
    wave3_cleanup(mod);
    vh0340_cleanup(mod);
    vh_parity_cleanup(mod);

    unbind_owned_native_watches(rt, mod, false);
    wait_watch_calls_idle();

    const vise_host_api_v1* host = nullptr;
    std::vector<std::unique_ptr<ScriptRecord>> to_cancel;
    {
        std::scoped_lock dispatch_lock(rt.key_dispatch_mutex);
        std::scoped_lock lock(rt.mutex);
        host = rt.host;
        const void* const current_fiber = IsThreadAFiber() ? GetCurrentFiber() : nullptr;
        try {
            to_cancel.reserve(rt.scripts.size());
        } catch (...) {
        }
        for (auto it = rt.scripts.begin(); it != rt.scripts.end();) {
            if ((*it)->module == mod) {
                if (current_fiber && (*it)->running_fiber == current_fiber) {
                    (*it)->unregister_requested = true;
                    ++it;
                } else {
                    try {
                        to_cancel.push_back(std::move(*it));
                        it = rt.scripts.erase(it);
                    } catch (...) {
                        (*it)->unregister_requested = true;
                        ++it;
                    }
                }
            } else {
                ++it;
            }
        }
        std::erase_if(rt.unload_handlers, [mod](const UnloadHandlerRecord& rec) {
            return rec.module == mod;
        });
        std::erase_if(rt.key_handlers, [module](KeyboardHandler handler) {
#ifdef VISE_VH_PENGVIN
            return module_from_address(reinterpret_cast<const void*>(handler)) == module;
#else
            HMODULE owner = nullptr;
            return GetModuleHandleExW(GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS |
                                     GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
                                     reinterpret_cast<LPCWSTR>(handler), &owner) && owner == module;
#endif
        });
    }
    if (host && host->unregister_script) {
        for (const auto& record : to_cancel) {
            if (vise_handle_valid(record->fiber_handle))
                (void)host->unregister_script(host->ctx, record->fiber_handle);
        }
    }

    cleanup_module_resources(rt, mod, false, true);
}

constexpr const wchar_t* kHookKeyNames[VH_KEY_COUNT]{L"console_key", L"reload_key"};

void read_hook_settings(ViceHookRuntime& rt)
{
    const auto path = rt.self_dir / L"ViceHook.ini";
    const int reload = static_cast<int>(
        GetPrivateProfileIntW(L"keys", kHookKeyNames[VH_KEY_RELOAD], VK_SCROLL, path.c_str()));
    rt.hook_keys = {0, (valid_hook_key(reload) && reload != VK_OEM_3) ? reload : VK_SCROLL};
    rt.perf_log = GetPrivateProfileIntW(L"debug", L"perf_log", 0, path.c_str()) != 0;
    rt.pad_holds_enabled.store(GetPrivateProfileIntW(L"input", L"pad_holds", 1, path.c_str()) != 0,
                               std::memory_order_release);
    rt.perf_since = std::chrono::steady_clock::now();
}

constexpr int kNativeFaultCutoff = 3;

std::mutex g_fault_mu;
std::unordered_map<uint64_t, int> g_fault_run;
std::atomic<bool> g_logged_off_fiber{false};

std::mutex g_mouse_mu;
HANDLE g_mouse_thread = nullptr;
std::atomic<DWORD> g_mouse_thread_id{0};
std::atomic<bool> g_mouse_hook_live{false};
std::atomic<uint32_t> g_mouse_buttons{0};
std::atomic<int32_t> g_mouse_wheel{0};
std::atomic<uint32_t> g_mouse_game_saw{0};

#ifdef VISE_VH_PENGVIN
// PengVIn port: the host's on_mouse reports are what WH_MOUSE_LL sees on Windows. They only come
// while the title has the mouse, so every report is over the game (mouse_over_game).
std::atomic<uint32_t> g_mouse_held_report{0};

void start_mouse_hook()
{
    g_mouse_held_report.store(0u, std::memory_order_relaxed);
    g_mouse_buttons.store(0u, std::memory_order_relaxed);
    g_mouse_game_saw.store(0u, std::memory_order_relaxed);
    g_mouse_hook_live.store(true, std::memory_order_release);
}

void stop_mouse_hook()
{
    g_mouse_hook_live.store(false, std::memory_order_release);
}
#else
HANDLE mouse_queue_event() noexcept
{
    static HANDLE event = CreateEventW(nullptr, TRUE, FALSE, nullptr);
    return event;
}

bool mouse_over_game(POINT pt) noexcept
{
    const HWND foreground = GetForegroundWindow();
    DWORD pid = 0;
    GetWindowThreadProcessId(foreground, &pid);
    RECT client{};
    if (pid != GetCurrentProcessId() || !GetClientRect(foreground, &client) ||
        !ScreenToClient(foreground, &pt)) {
        return false;
    }
    return pt.x >= 0 && pt.y >= 0 && pt.x < client.right && pt.y < client.bottom;
}

LRESULT CALLBACK mouse_proc(int code, WPARAM msg, LPARAM lp) noexcept
{
    if (code != HC_ACTION)
        return CallNextHookEx(nullptr, code, msg, lp);
    const auto* info = reinterpret_cast<const MSLLHOOKSTRUCT*>(lp);
    uint32_t bit = 0u;
    bool down = false;
    if (msg == WM_LBUTTONDOWN || msg == WM_LBUTTONUP) {
        bit = 1u;
        down = msg == WM_LBUTTONDOWN;
    } else if (msg == WM_RBUTTONDOWN || msg == WM_RBUTTONUP) {
        bit = 2u;
        down = msg == WM_RBUTTONDOWN;
    } else if (msg == WM_MBUTTONDOWN || msg == WM_MBUTTONUP) {
        bit = 4u;
        down = msg == WM_MBUTTONDOWN;
    }
    if (bit != 0u) {
        uint32_t buttons = g_mouse_buttons.load(std::memory_order_relaxed);
        vise::compat::vh_mouse_set_button(buttons, bit, down);
        g_mouse_buttons.store(buttons, std::memory_order_relaxed);
    }
    if (msg == WM_MOUSEWHEEL) {
        int32_t wheel = g_mouse_wheel.load(std::memory_order_relaxed);
        const auto delta = static_cast<int32_t>(static_cast<short>(HIWORD(info->mouseData)));
        vise::compat::vh_mouse_add_wheel(wheel, delta);
        g_mouse_wheel.store(wheel, std::memory_order_relaxed);
    }
    if (bit == 0u && msg != WM_MOUSEWHEEL)
        return CallNextHookEx(nullptr, code, msg, lp);

    const bool over = mouse_over_game(info->pt);
    const uint32_t flags = runtime().input_block_flags.load(std::memory_order_acquire);
    uint32_t saw = g_mouse_game_saw.load(std::memory_order_relaxed);
    if (vise::compat::vh_mouse_eat(flags, over, bit, down, saw))
        return 1;
    if (bit != 0u) {
        vise::compat::vh_mouse_note_game_saw(saw, bit, down);
        g_mouse_game_saw.store(saw, std::memory_order_relaxed);
    }
    return CallNextHookEx(nullptr, code, msg, lp);
}

DWORD WINAPI mouse_thread_main(void*)
{
    MSG kick{};
    PeekMessageW(&kick, nullptr, WM_USER, WM_USER, PM_NOREMOVE);
    g_mouse_thread_id.store(GetCurrentThreadId());
    if (const HANDLE ready = mouse_queue_event())
        SetEvent(ready);
    const HHOOK hook = SetWindowsHookExW(WH_MOUSE_LL, mouse_proc, nullptr, 0);
    g_mouse_hook_live.store(hook != nullptr, std::memory_order_release);
    MSG msg{};
    while (GetMessageW(&msg, nullptr, 0, 0) > 0) {
        TranslateMessage(&msg);
        DispatchMessageW(&msg);
    }
    if (hook)
        UnhookWindowsHookEx(hook);
    g_mouse_hook_live.store(false, std::memory_order_release);
    g_mouse_thread_id.store(0);
    return 0;
}

void start_mouse_hook()
{
    std::scoped_lock lock(g_mouse_mu);
    if (g_mouse_thread)
        return;
    if (const HANDLE ready = mouse_queue_event())
        ResetEvent(ready);
    g_mouse_thread_id.store(0);
    g_mouse_thread = CreateThread(nullptr, 0, mouse_thread_main, nullptr, 0, nullptr);
    if (!g_mouse_thread)
        return;
    if (const HANDLE ready = mouse_queue_event())
        WaitForSingleObject(ready, 2000);
}

void stop_mouse_hook()
{
    HANDLE thread = nullptr;
    {
        std::scoped_lock lock(g_mouse_mu);
        thread = g_mouse_thread;
        g_mouse_thread = nullptr;
    }
    if (!thread)
        return;
    if (const HANDLE ready = mouse_queue_event())
        WaitForSingleObject(ready, 2000);
    const DWORD id = g_mouse_thread_id.load();
    if (id != 0u)
        PostThreadMessageW(id, WM_QUIT, 0, 0);
    WaitForSingleObject(thread, 3000);
    CloseHandle(thread);
}
#endif // VISE_VH_PENGVIN

bool native_on_script_fiber() noexcept
{
    if (g_in_on_load || g_in_native_watcher)
        return false;
    auto& rt = runtime();
    if (g_in_unload_handler) {
        const DWORD script_tid = rt.script_thread_id.load(std::memory_order_acquire);
        return script_tid != 0u && script_tid == GetCurrentThreadId();
    }
    std::scoped_lock lock(rt.mutex);
    return on_script_fiber(rt) || g_in_plugin_callback;
}

void note_native_refused() noexcept
{
    if (!g_logged_off_fiber.exchange(true, std::memory_order_relaxed))
        log_to_host(VISE_LOG_WARN, "[ViceHook] a native was called off the script fiber: refused");
}

int fault_run(uint64_t hash) noexcept
{
    try {
        std::scoped_lock lock(g_fault_mu);
        const auto it = g_fault_run.find(hash);
        return it == g_fault_run.end() ? 0 : it->second;
    } catch (...) {
        return 0;
    }
}

void note_fault_result(uint64_t hash, bool faulted) noexcept
{
    int run = 0;
    try {
        std::scoped_lock lock(g_fault_mu);
        int& slot = g_fault_run[hash];
        slot = faulted ? slot + 1 : 0;
        run = slot;
    } catch (...) {
        return;
    }
    if (!faulted || run != kNativeFaultCutoff)
        return;
    char msg[160];
    std::snprintf(msg, sizeof(msg),
                  "[ViceHook] native 0x%016llX faulted %d calls in a row: not called again this session",
                  static_cast<unsigned long long>(hash), kNativeFaultCutoff);
    log_to_host(VISE_LOG_WARN, msg);
}

void reset_native_faults() noexcept
{
    try {
        std::scoped_lock lock(g_fault_mu);
        g_fault_run.clear();
    } catch (...) {
    }
    g_logged_off_fiber.store(false, std::memory_order_relaxed);
}

int call_native_seh(const vise_host_api_v1* host, uint64_t hash, vise_native_ctx_v1* call) noexcept
{
#ifdef _MSC_VER
    __try {
        return host->invoke_native(host->ctx, hash, call) == VISE_OK ? 0 : 1;
    } __except (EXCEPTION_EXECUTE_HANDLER) {
        return 2;
    }
#elif defined(VISE_VH_PENGVIN)
    vise_status_t status = VISE_ERR_INTERNAL;
    if (!vise::compat::vh_platform::guarded_call([&]() { status = host->invoke_native(host->ctx, hash, call); }))
        return 2;
    return status == VISE_OK ? 0 : 1;
#else
    return host->invoke_native(host->ctx, hash, call) == VISE_OK ? 0 : 1;
#endif
}

bool name_is(const char* name, const char* const* table, size_t count) noexcept
{
    for (size_t i = 0; i < count; ++i) {
        if (std::strcmp(name, table[i]) == 0)
            return true;
    }
    return false;
}

int probe_hook_feature(const char* name) noexcept
{
    if (!name || name[0] == '\0')
        return -1;
    static constexpr const char* scene_exports[] = {
        "animSceneMake", "animSceneRelease", "animSceneBind", "animSceneStart", "animSceneEnter",
        "animSceneState", "animSceneSet", "animSceneGet", "animSceneList",
    };
    if (name_is(name, scene_exports, std::size(scene_exports)) || std::strcmp(name, "phoneReminders") == 0) {
        auto& rt = runtime();
        std::scoped_lock lock(rt.mutex);
        if (!rt.canonical_name)
            return 0;
        return name[0] == 'p' ? rt.services.phone_reminders != nullptr
                              : rt.services.scene_pin && rt.services.scene_target && rt.services.scene_release;
    }
    if (const int ext030 = extended030_feature(name); ext030 != -2)
        return runtime().canonical_name ? ext030 : 0;
    if (const int w3 = wave3_feature(name); w3 != -2)
        return runtime().canonical_name ? w3 : 0;
    if (const int ext034 = vh0340_feature(name); ext034 != -2)
        return runtime().canonical_name ? ext034 : 0;
    if (const int parity = vh_parity_feature(name); parity != -2)
        return runtime().canonical_name ? parity : 0;
    if (const int ext038 = vh0380_feature(name); ext038 != -2)
        return runtime().canonical_name ? ext038 : 0;
    static constexpr const char* exports[] = {
#define VH_EXPORT(symbol, since) #symbol,
#include "../exports0200.inc"
        "vehicleModFits",
#undef VH_EXPORT
    };
    if (!name_is(name, exports, std::size(exports)))
        return -1;
    const int platform_hook = platform_hook_feature(name);
    if (platform_hook != -2)
        return runtime().canonical_name ? platform_hook : 0;
    const int extended = extended_feature(name);
    if (extended != -2)
        return runtime().canonical_name ? extended : 0;

    static constexpr const char* kUnavailable[] = {
        "giveItem", "spawnPedOutfit",
        "mapMarkerSprite", "mapMarkerColour", "mapMarkerScale", "mapMarkerInfo",
        "moneyGet", "moneyAdd",
        "memRead", "memWrite", "patternFind", "getGameImage",
        "getPluginTime",
        "presentRegister", "presentUnregister", "presentSeen",
    };
    static constexpr const char* kStory[] = {
        "addStoryCash", "flowRun", "getFlowState", "setFlowRunning", "getFlowActiveNodes",
    };
    static constexpr const char* kReady[] = {
        "scriptRegister", "scriptRegisterAdditionalThread", "scriptUnregister", "scriptWait",
        "nativeInit", "nativePush64", "nativeCall", "nativeExists",
        "keyboardHandlerRegister", "keyboardHandlerUnregister", "blockGameInput", "blockGameKey",
        "getPadState", "getPadKind", "getMouseState",
        "drawRect", "drawText", "drawTextFont", "drawPoly", "drawLine", "beginMask", "endMask",
        "createTexture", "createTextureFromPixels", "setTexturePixels", "drawImage", "drawImageAdd",
        "drawImageFrame", "getImageInfo", "createFont", "getTextWidthFont",
        "preloadTextures", "releaseTexture", "showNotification", "getTextWidth", "keyToText",
        "spawnObject", "spawnVehicle", "spawnPed", "giveWeapon",
        "getVehicleParts", "addVehiclePart", "removeVehiclePart", "vehicleModFits",
        "holdGameSaves", "dropHeldSaves", "autosaveRunning",
        "getGameVersion", "getGameBuildName", "gameStoryKnown", "getGameBase",
        "getHookVersion", "getHookFeature", "getHookBuild", "getHookKey", "setHookKey",
        "logLine", "getNativeCount", "getLayerName", "getLogPath", "getPatterns",
        "pluginsReload", "requestPluginReload", "getPluginCount", "getPluginInfo",
        "setPerfLog", "gameInView", "unloadHandlerRegister", "nativeWatch",
        "phoneAppAdd", "phoneAppRemove", "phoneAppShown",
        "mapMarkerAdd", "mapMarkerAddForEntity", "mapMarkerMove", "mapMarkerRemove", "mapMarkerName",
    };
    const bool unavailable = name_is(name, kUnavailable, std::size(kUnavailable));
    const bool story = name_is(name, kStory, std::size(kStory));
    const bool ready = name_is(name, kReady, std::size(kReady));
    if (!unavailable && !story && !ready)
        return 0;
    if (!runtime().canonical_name)
        return 0;
    if (unavailable)
        return 0;
    if (story)
        return gameStoryKnown() ? 1 : 0;
    return 1;
}

} // namespace

#if defined(_WIN32) && !defined(PENGVIN_NATIVE)
BOOL WINAPI DllMain(HINSTANCE instance, DWORD reason, LPVOID /*reserved*/)
{
    if (reason == DLL_PROCESS_ATTACH) {
        DisableThreadLibraryCalls(instance);
        wchar_t path_buf[MAX_PATH * 2]{};
        const DWORD len = GetModuleFileNameW(instance, path_buf,
                                             static_cast<DWORD>(std::size(path_buf)));
        if (len > 0 && len < std::size(path_buf)) {
            try {
                const std::filesystem::path path(path_buf, path_buf + len);
                auto& rt = runtime();
                rt.self_dir = path.parent_path();
                rt.canonical_name = CompareStringOrdinal(path.filename().c_str(), -1,
                                                          L"ViceHook.dll", -1, TRUE) == CSTR_EQUAL;
            } catch (...) {
            }
        }
    }
    return TRUE;
}
#elif defined(VISE_VH_PENGVIN)
// PengVIn port: DllMain's attach. The bridge is part of libvise.so, so its name is always right.
void vise::compat::vicehook_port_attach(const std::filesystem::path& self_dir) noexcept
{
    try {
        auto& rt = runtime();
        rt.self_dir = self_dir;
        rt.canonical_name = true;
    } catch (...) {
    }
}
#endif

// --- VISE host binding exports ---

extern "C" {

VISE_PLUGIN_EXPORT vise_status_t VISE_CALL vise_compat_vicehook_init(
    const vise_host_api_v1* host,
    vise_plugin_info_v1* info)
{
    if (!host || !info || !vise_host_compatible(host))
        return VISE_ERR_ABI_MISMATCH;

    static constexpr char kName[] = "vise-compat-vicehook";
    static constexpr char kVersion[] = "0.38.0-compat";
    static constexpr char kAuthor[] = "VISE";

    info->size = sizeof(vise_plugin_info_v1);
    info->abi_major = VISE_ABI_MAJOR;
    info->abi_minor = VISE_ABI_MINOR;
    info->name = {kName, sizeof(kName) - 1u};
    info->version = {kVersion, sizeof(kVersion) - 1u};
    info->author = {kAuthor, sizeof(kAuthor) - 1u};

    auto& rt = runtime();
    if (!rt.canonical_name) {
        constexpr std::string_view message = "[ViceHook] bridge must be loaded as ViceHook.dll";
        if (host->log)
            host->log(host->ctx, VISE_LOG_WARN, {message.data(), message.size()});
        return VISE_ERR_INVALID_ARG;
    }
    vise_handle_t tick_h{};
    vise_handle_t hud_h{};
    vise_handle_t key_h{};

#ifdef VISE_VH_PENGVIN
    const HANDLE token = vise::compat::vh_platform::acquire_process_token();
    if (!token) {
#else
    wchar_t token_name[64]{};
    std::swprintf(token_name, std::size(token_name), L"Local\\VISE.ViceHook.%lu", GetCurrentProcessId());
    const HANDLE token = CreateMutexW(nullptr, FALSE, token_name);
    if (!token)
        return VISE_ERR_UNAVAILABLE;
    if (GetLastError() == ERROR_ALREADY_EXISTS) {
        CloseHandle(token);
#endif
        constexpr std::string_view message = "[ViceHook] another VISE bridge is already attached";
        if (host->log)
            host->log(host->ctx, VISE_LOG_WARN, {message.data(), message.size()});
        return VISE_ERR_ALREADY_REGISTERED;
    }

    if (host->register_tick(host->ctx, &bridge_tick, nullptr, &tick_h) != VISE_OK) {
        CloseHandle(token);
        return VISE_ERR_INTERNAL;
    }
    if (host->register_hud)
        (void)host->register_hud(host->ctx, &bridge_hud, nullptr, &hud_h);
    if (host->register_key)
        (void)host->register_key(host->ctx, &bridge_key, nullptr, &key_h);

    bool reload_collides_insert = false;
    {
        std::scoped_lock lock(rt.mutex);
        rt.host = host;
        rt.process_token = token;
        rt.tick_handle = tick_h;
        rt.hud_handle = hud_h;
        rt.key_handle = key_h;
        try {
            read_hook_settings(rt);
        } catch (...) {
        }
        reload_collides_insert = (rt.hook_keys[VH_KEY_RELOAD] == VK_INSERT);
        for (auto& rec : rt.scripts) {
            if (!rec->unregister_requested) {
                rec->fiber_handle = {};
                rec->pending_spawn = true;
                rec->spawn_refused = false;
                rec->running_fiber = nullptr;
            }
        }
    }
    if (reload_collides_insert) {
        log_to_host(VISE_LOG_WARN,
                    "[ViceHook] ViceHook.ini binds reload_key=45 (Insert), which collides with VISE Menu; "
                    "change reload_key=145 (Scroll Lock) to avoid reloading plugins when pressing Insert");
    }
    start_mouse_hook();
    if (vise::compat::install_game_keyboard_block(&game_hides_polled_key, &game_blanks_polled_keyboard)) {
        g_logged_keyboard_block.store(true, std::memory_order_relaxed);
        log_to_host(VISE_LOG_INFO, "[ViceHook] blocking polled keyboard input from the runner");
    }
    return VISE_OK;
}

VISE_PLUGIN_EXPORT void VISE_CALL vise_compat_vicehook_shutdown(const vise_host_api_v1* /*host*/)
{
    vise::compat::uninstall_game_keyboard_block();
    g_logged_keyboard_block.store(false, std::memory_order_relaxed);
    stop_mouse_hook();
    vise::compat::stop_vicehook_pad();
    reset_native_faults();
    auto& rt = runtime();
    std::shared_future<vise::compat::PartCatalog> pending_parts;
    {
        std::scoped_lock lock(rt.mutex);
        pending_parts = std::move(rt.parts);
    }
    if (pending_parts.valid())
        pending_parts.wait();
    rt.raster.stop(); // before the lock: the raster thread takes it to hand over pictures

    std::vector<UnloadHandlerRecord> remaining_unloads;
    {
        std::scoped_lock lock(rt.mutex);
        remaining_unloads.swap(rt.unload_handlers);
    }
    run_unload_handlers(remaining_unloads);
    unbind_owned_native_watches(rt, nullptr, true);
    wait_watch_calls_idle();
    cleanup_module_resources(rt, nullptr, true, true);
    platform_hooks_shutdown();
    wave3_cleanup(nullptr);
    vh0340_shutdown();
    vh_parity_shutdown();

    std::scoped_lock lock(rt.mutex);
    if (rt.host)
        rt.flow.stop(*rt.host);
    rt.flow = {};
    rt.host = nullptr;
    rt.tick_handle = {};
    rt.hud_handle = {};
    rt.key_handle = {};
    rt.reported_window_owner = nullptr;
    rt.raster_had_content = false;
    rt.wndproc_key_seen.store(false, std::memory_order_release);
    rt.bridge_hud_seen.store(false, std::memory_order_release);
    rt.last_kbd_fallback_ms = 0u;
    rt.live_game.store(false, std::memory_order_release);
    rt.viewport_w.store(0.0f, std::memory_order_release);
    rt.viewport_h.store(0.0f, std::memory_order_release);
    rt.script_thread_id.store(0u, std::memory_order_release);
    rt.unload_handlers.clear();
    rt.native_watchers.clear();
    rt.phone_apps.clear();
    rt.map_markers.clear();
    rt.pending_blip_removals.clear();
    rt.pending_phone_removals.clear();
    rt.flow_stopped_while_ticking = false;
    rt.logged_flow_toggle_unsupported = false;
    rt.logged_native_watch_refused = false;
    for (auto& rec : rt.scripts) {
        rec->fiber_handle = {};
        rec->pending_spawn = true;
        rec->spawn_refused = false;
        rec->running_fiber = nullptr;
    }
    rt.keyboard_block_armed_ms.store(0u, std::memory_order_relaxed);
    rt.input_block_flags.store(0u, std::memory_order_release);
    if (rt.pad_nav_suppressed.exchange(false, std::memory_order_acq_rel))
        vise::compat::set_vicehook_pad_suppress_mask(0u);
    rt.overlay.clear_all();
    rt.key_down_state.fill(false);
    for (auto& k : rt.live_key_snapshot)
        k.store(false, std::memory_order_relaxed);
    rt.last_tick_ms.store(0u, std::memory_order_release);
    rt.last_key_query_ms.store(0u, std::memory_order_release);
    rt.raster_retry = {};
    rt.fg_in_front.store(false, std::memory_order_release);
    rt.in_view_snapshot.store(false, std::memory_order_release);
    rt.pad_holds_enabled.store(true, std::memory_order_release);
    rt.key_event_count = 0;
    rt.pad_keys = 0;
    rt.queued_notifications.clear();
    for (auto& key : rt.blocked_keys)
        key.store(false, std::memory_order_relaxed);
    rt.reload_queued = false;
    rt.reloading = false;
    rt.plugins.clear();
    if (rt.process_token) {
        CloseHandle(rt.process_token);
        rt.process_token = nullptr;
    }
}

VISE_PLUGIN_EXPORT int VISE_CALL vise_compat_vicehook_configure(
    const vise_vh_compat_services_v1* services, vise_vh_compat_control_v1* control)
{
    auto& rt = runtime();
    if (!services) {
        vise::compat::drop_scenes(nullptr);
        platform_hooks_shutdown();
        extended_cleanup(nullptr);
        wave3_cleanup(nullptr);
        vh0340_shutdown();
        vh_parity_shutdown();
    }
    rt.raster.stop(); // restarted on the next tick if the new services can show its pictures
    std::scoped_lock lock(rt.mutex);
    rt.raster_had_content = false;
    rt.wndproc_key_seen.store(false, std::memory_order_release);
    rt.bridge_hud_seen.store(false, std::memory_order_release);
    rt.last_kbd_fallback_ms = 0u;
    if (!services) {
        rt.services = {};
        rt.live_game.store(false, std::memory_order_release);
        rt.layer.clear();
        rt.log_path.clear();
        rt.patterns.clear();
        return 1;
    }
    constexpr uint32_t kMinServicesSize =
        static_cast<uint32_t>(offsetof(vise_vh_compat_services_v1, autosave_running) +
                              sizeof(services->autosave_running));
    if (services->size < kMinServicesSize || !control || control->size < sizeof(*control))
        return 0;
    const auto text = [](vise_str_view_t view) {
        return view.data ? std::string(view.data, view.len) : std::string{};
    };
    try {
        rt.layer = text(services->layer);
        rt.log_path = text(services->log_path);
        rt.patterns = text(services->patterns);
    } catch (...) {
        return 0;
    }
    rt.services = {};
    const size_t copy_bytes = std::min<size_t>(services->size, sizeof(rt.services));
    std::memcpy(&rt.services, services, copy_bytes);
    rt.services.size = static_cast<uint32_t>(copy_bytes);
    rt.live_game.store(rt.services.live_game != 0, std::memory_order_release);
    constexpr uint32_t kDrawImageEnd =
        static_cast<uint32_t>(offsetof(vise_vh_compat_services_v1, draw_image) +
                              sizeof(rt.services.draw_image));
    if (services->size < kDrawImageEnd)
        rt.services.draw_image = nullptr;
    if (!has_layer_services(*services)) {
        rt.services.layer_update = nullptr;
        rt.services.layer_draw = nullptr;
    }
    constexpr uint32_t kGameUiEnd =
        static_cast<uint32_t>(offsetof(vise_vh_compat_services_v1, get_gameui_api) +
                              sizeof(rt.services.get_gameui_api));
    if (services->size < kGameUiEnd)
        rt.services.get_gameui_api = nullptr;
    constexpr uint32_t kSetFlowEnd =
        static_cast<uint32_t>(offsetof(vise_vh_compat_services_v1, set_flow_running) +
                              sizeof(rt.services.set_flow_running));
    if (services->size < kSetFlowEnd)
        rt.services.set_flow_running = nullptr;
    constexpr uint32_t kNativeWatchEnd =
        static_cast<uint32_t>(offsetof(vise_vh_compat_services_v1, native_watch) +
                              sizeof(rt.services.native_watch));
    if (services->size < kNativeWatchEnd)
        rt.services.native_watch = nullptr;
    constexpr uint32_t kNativeTapEnd =
        static_cast<uint32_t>(offsetof(vise_vh_compat_services_v1, native_watch_tap) +
                              sizeof(rt.services.native_watch_tap));
    if (services->size < kNativeTapEnd)
        rt.services.native_watch_tap = nullptr;
    if (services->size < offsetof(vise_vh_compat_services_v1, set_game_image) + sizeof(rt.services.set_game_image))
        rt.services.set_game_image = nullptr;
    if (services->size < offsetof(vise_vh_compat_services_v1, get_anim_pose_api) + sizeof(rt.services.get_anim_pose_api))
        rt.services.get_anim_pose_api = nullptr;
    if (services->size < offsetof(vise_vh_compat_services_v1, phone_reminders) + sizeof(rt.services.phone_reminders))
        rt.services.phone_reminders = nullptr;
    if (services->size < offsetof(vise_vh_compat_services_v1, scene_release) + sizeof(rt.services.scene_release)) {
        rt.services.scene_pin = nullptr;
        rt.services.scene_target = nullptr;
        rt.services.scene_release = nullptr;
    }
    if (services->size < offsetof(vise_vh_compat_services_v1, pause_row_state) + sizeof(rt.services.pause_row_state))
        rt.services.pause_row_state = nullptr;
    if (services->size < offsetof(vise_vh_compat_services_v1, radio_station_key) + sizeof(rt.services.radio_station_key))
        rt.services.radio_station_key = nullptr;
    if (services->size < offsetof(vise_vh_compat_services_v1, item_info_has) + sizeof(rt.services.item_info_has)) {
        rt.services.item_info_add = nullptr;
        rt.services.item_info_remove = nullptr;
        rt.services.item_info_has = nullptr;
    }
    if (services->size < offsetof(vise_vh_compat_services_v1, item_price_has) + sizeof(rt.services.item_price_has)) {
        rt.services.item_price_add = nullptr;
        rt.services.item_price_remove = nullptr;
        rt.services.item_price_has = nullptr;
    }
    if (services->size < offsetof(vise_vh_compat_services_v1, wardrobe_items) + sizeof(rt.services.wardrobe_items))
        rt.services.wardrobe_items = nullptr;
    if (services->size < offsetof(vise_vh_compat_services_v1, capture_frame) + sizeof(rt.services.capture_frame))
        rt.services.capture_frame = nullptr;
    rt.services.layer = {};
    rt.services.log_path = {};
    rt.services.patterns = {};
    *control = {sizeof(*control), take_reload, finish_reload, clear_plugins,
                record_plugin, on_load, key_blocked, before_unload};
    return 1;
}

VISE_PLUGIN_EXPORT void VISE_CALL vise_compat_vicehook_set_native_exists(
    vise_compat_native_exists_fn fn,
    void* ctx)
{
    auto& rt = runtime();
    std::scoped_lock lock(rt.mutex);
    rt.native_exists_fn = fn;
    rt.native_exists_ctx = ctx;
}

VISE_PLUGIN_EXPORT int VISE_CALL vise_compat_vicehook_get_stats(
    vise_vh_compat_stats_v1* out_stats)
{
    if (!out_stats || out_stats->size < sizeof(vise_vh_compat_stats_v1))
        return 0;

    auto& rt = runtime();
    uint32_t active = 0u;
    uint32_t pending = 0u;
    uint32_t handlers = 0u;
    bool attached = false;
    {
        std::scoped_lock lock(rt.mutex);
        attached = (rt.host != nullptr);
        for (const auto& rec : rt.scripts) {
            if (rec->unregister_requested)
                continue;
            if (rec->pending_spawn)
                ++pending;
            else
                ++active;
        }
        handlers = static_cast<uint32_t>(rt.key_handlers.size());
    }

    const auto ov = rt.overlay.stats();
    out_stats->size = sizeof(vise_vh_compat_stats_v1);
    out_stats->host_attached = attached ? 1u : 0u;
    out_stats->active_scripts = active;
    out_stats->pending_scripts = pending;
    out_stats->keyboard_handlers = handlers;
    out_stats->input_block_flags = rt.input_block_flags.load(std::memory_order_acquire);
    out_stats->overlay_commands =
        static_cast<uint32_t>(ov.published_commands != 0u ? ov.published_commands : ov.pending_commands);
    out_stats->active_notifications = static_cast<uint32_t>(ov.active_notifications);
    out_stats->loaded_textures = static_cast<uint32_t>(ov.loaded_textures);
    return 1;
}

} // extern "C"

// --- ViceHook.dll Public C ABI Exports ---

VH_API void scriptRegister(HMODULE module, void (*main)(void))
{
    if (!module || !main)
        return;
    auto& rt = runtime();
    std::scoped_lock lock(rt.mutex);
    try {
        auto rec = std::make_unique<ScriptRecord>();
        rec->module = module;
        rec->entry = main;
        rec->pending_spawn = true;
        rec->unregister_requested = false;
        rt.scripts.push_back(std::move(rec));
    } catch (...) {
    }
}

VH_API void scriptRegisterAdditionalThread(HMODULE module, void (*main)(void))
{
    scriptRegister(module, main);
}

VH_API void scriptUnregister(HMODULE module)
{
    if (!module)
        return;
    auto& rt = runtime();
    std::scoped_lock lock(rt.mutex);
    for (auto it = rt.scripts.begin(); it != rt.scripts.end();) {
        if ((*it)->module == module) {
            if (!rt.host || (*it)->pending_spawn || !vise_handle_valid((*it)->fiber_handle)) {
                it = rt.scripts.erase(it);
            } else {
                (*it)->unregister_requested = true;
                ++it;
            }
        } else {
            ++it;
        }
    }
}

VH_API void scriptWait(DWORD ms)
{
    if (g_in_plugin_callback)
        return;
    if (g_in_unload_handler || g_in_native_watcher || g_in_on_load)
        return;
    const vise_host_api_v1* host = nullptr;
    {
        auto& rt = runtime();
        std::scoped_lock lock(rt.mutex);
        if (!on_script_fiber(rt))
            return;
        host = rt.host;
    }
    if (!host || !host->script_wait)
        return;
    layer_auto_end();
    if (ms == 0u) {
        (void)host->script_wait(host->ctx, 0.0);
        return;
    }
    DWORD remaining = ms;
    while (remaining > 0u) {
        const DWORD slice = remaining > 60000u ? 60000u : remaining;
        if (host->script_wait(host->ctx, static_cast<double>(slice)) != VISE_OK)
            break;
        remaining -= slice;
    }
}

VH_API void nativeInit(uint64_t id)
{
    if (!native_on_script_fiber()) {
        note_native_refused();
        return;
    }
    g_tls_stage.hash = id;
    g_tls_stage.arg_count = 0u;
    g_tls_stage.returns.fill(0u);
}

VH_API void nativePush64(uint64_t cell)
{
    if (!native_on_script_fiber()) {
        note_native_refused();
        return;
    }
    if (g_tls_stage.arg_count < VISE_NATIVE_MAX_ARGS)
        g_tls_stage.args[g_tls_stage.arg_count++] = cell;
}

VH_API uint64_t* nativeCall(void)
{
    if (!native_on_script_fiber()) {
        note_native_refused();
        thread_local std::array<uint64_t, 16> none{};
        none.fill(0u);
        return none.data();
    }

    g_tls_stage.returns.fill(0u);
    const auto* host = game_host();
    if (!host || !host->invoke_native || g_tls_stage.hash == 0u)
        return g_tls_stage.returns.data();
    if (fault_run(g_tls_stage.hash) >= kNativeFaultCutoff)
        return g_tls_stage.returns.data();

    vise_native_ctx_v1 call{};
    call.size = sizeof(call);
    call.arg_count = g_tls_stage.arg_count;
    for (uint32_t i = 0; i < call.arg_count; ++i)
        call.args[i] = g_tls_stage.args[i];

    const int code = call_native_seh(host, g_tls_stage.hash, &call);
    if (code == 0) {
        const uint32_t count = std::min<uint32_t>(call.return_count, VISE_NATIVE_MAX_RETURNS);
        for (uint32_t i = 0; i < count; ++i)
            g_tls_stage.returns[i] = call.returns[i];
    }
    note_fault_result(g_tls_stage.hash, code == 2);
    return g_tls_stage.returns.data();
}

VH_API BOOL nativeExists(uint64_t id)
{
    if (id == 0u)
        return FALSE;
    vise_compat_native_exists_fn fn = nullptr;
    void* ctx = nullptr;
    {
        auto& rt = runtime();
        std::scoped_lock lock(rt.mutex);
        fn = rt.native_exists_fn;
        ctx = rt.native_exists_ctx;
    }
    if (!fn)
        return FALSE;
    return fn(ctx, id) != 0 ? TRUE : FALSE;
}

VH_API void keyboardHandlerRegister(KeyboardHandler handler)
{
    if (!handler)
        return;
    auto& rt = runtime();
    std::scoped_lock lock(rt.mutex);
    if (std::find(rt.key_handlers.begin(), rt.key_handlers.end(), handler) != rt.key_handlers.end())
        return;
    try {
        rt.key_handlers.push_back(handler);
    } catch (...) {
    }
}

VH_API void keyboardHandlerUnregister(KeyboardHandler handler)
{
    if (!handler)
        return;
    auto& rt = runtime();
    std::scoped_lock lock(rt.mutex);
    std::erase(rt.key_handlers, handler);
}

VH_API void blockGameInput(uint32_t what)
{
    auto& rt = runtime();
    uint32_t masked = what & (VH_BLOCK_KEYBOARD | VH_BLOCK_PAD_NAV | VH_BLOCK_MOUSE);
    // Bit 8 is the 0.15 cursor flag. No clip layer: fold it into the mouse block and
    // do not store the bit, so vh_mouse_eat keeps seeing VH_BLOCK_MOUSE.
    if ((what & VH_BLOCK_MOUSE_POINTER) != 0u)
        masked |= VH_BLOCK_MOUSE;
    if ((masked & VH_BLOCK_KEYBOARD) != 0u)
        ensure_keyboard_hooks();
    rt.input_block_flags.fetch_or(masked, std::memory_order_acq_rel);
    if ((masked & VH_BLOCK_KEYBOARD) != 0u)
        rt.keyboard_block_armed_ms.store(GetTickCount64(), std::memory_order_release);
    if ((masked & VH_BLOCK_PAD_NAV) != 0u) {
        rt.pad_nav_suppressed.store(true, std::memory_order_release);
        vh0340_sync_pad_suppress_mask(true);
    }
}

VH_API BOOL getPadState(VhPad* out)
{
    if (!out)
        return FALSE;
    HMODULE caller = nullptr;
    {
        auto& rt = runtime();
        std::scoped_lock lock(rt.mutex);
        if (!on_script_fiber(rt)) {
            *out = {};
            return FALSE;
        }
        caller = current_script_module(rt, _ReturnAddress());
    }
    if (caller && input_owner_blocks_module(caller)) {
        *out = {};
        return FALSE;
    }
    return vise::compat::read_vicehook_pad(*out) ? TRUE : FALSE;
}

VH_API int getPadKind(void)
{
    {
        auto& rt = runtime();
        std::scoped_lock lock(rt.mutex);
        if (!on_script_fiber(rt))
            return 0;
    }
    VhPad pad{};
    (void)vise::compat::read_vicehook_pad(pad);
    return vise::compat::vicehook_pad_kind();
}

VH_API BOOL getMouseState(VhMouse* out)
{
    if (!out || out->size < sizeof(VhMouse))
        return FALSE;
    HMODULE caller = nullptr;
    {
        auto& rt = runtime();
        std::scoped_lock lock(rt.mutex);
        caller = current_script_module(rt, _ReturnAddress());
    }
    const bool suppressed = caller && input_owner_blocks_module(caller);
    uint32_t buttons = g_mouse_buttons.load(std::memory_order_relaxed);
#ifdef VISE_VH_PENGVIN
    // The host's held buttons stand in for user32's (PENGVIN_MOUSE_LEFT/RIGHT/MIDDLE are 1/2/4).
    if (uint32_t held = 0u; !g_mouse_hook_live.load(std::memory_order_acquire) &&
                            vise::compat::vh_platform::mouse_buttons(held))
        buttons = held & 7u;
#else
    if (!g_mouse_hook_live.load(std::memory_order_acquire))
        buttons = vise::compat::vh_mouse_buttons_from_async();
#endif
    out->buttons = suppressed ? 0u : buttons;
    out->wheel = suppressed ? 0 : g_mouse_wheel.load(std::memory_order_relaxed);
    out->x = 0.0f;
    out->y = 0.0f;
    out->inside = FALSE;

#ifdef VISE_VH_PENGVIN
    bool inside = false;
    if (!vise::compat::vh_platform::pointer_in_window(out->x, out->y, inside)) {
        out->x = 0.0f;
        out->y = 0.0f;
        return FALSE;
    }
    out->inside = inside ? TRUE : FALSE;
    return TRUE;
#else
    const HWND foreground = GetForegroundWindow();
    DWORD pid = 0;
    GetWindowThreadProcessId(foreground, &pid);
    RECT client{};
    POINT cursor{};
    if (pid != GetCurrentProcessId() || !GetClientRect(foreground, &client) || client.right <= 0 ||
        client.bottom <= 0 || !GetCursorPos(&cursor) || !ScreenToClient(foreground, &cursor)) {
        return FALSE;
    }
    out->x = static_cast<float>(cursor.x) / static_cast<float>(client.right);
    out->y = static_cast<float>(cursor.y) / static_cast<float>(client.bottom);
    out->inside = cursor.x >= 0 && cursor.y >= 0 && cursor.x < client.right && cursor.y < client.bottom;
    return TRUE;
#endif
}

VH_API int getHookFeature(const char* name)
{
    return probe_hook_feature(name);
}

VH_API void drawRect(float x, float y, float w, float h, uint32_t rgba)
{
    if (layer_record_rect(x, y, w, h, rgba))
        return;
    runtime().overlay.add_rect(x, y, w, h, rgba);
}

VH_API void drawText(const char* utf8, float x, float y, float size, uint32_t rgba, int align)
{
    if (!utf8)
        return;
    if (layer_record_text(utf8, x, y, size, rgba, static_cast<int32_t>(align), 0))
        return;
    runtime().overlay.add_text(utf8, x, y, size, rgba, static_cast<int32_t>(align));
}

VH_API void drawTextFont(const char* utf8, float x, float y, float size, uint32_t rgba, int align, int font)
{
    if (!utf8)
        return;
    if (layer_record_text(utf8, x, y, size, rgba, static_cast<int32_t>(align), static_cast<int32_t>(font)))
        return;
    runtime().overlay.add_text(utf8, x, y, size, rgba, static_cast<int32_t>(align), static_cast<int32_t>(font));
}

VH_API void drawPoly(const float* xy, int n, uint32_t rgba)
{
    if (layer_record_polygon(xy, n, rgba))
        return;
    runtime().overlay.add_polygon(xy, n, rgba);
}

VH_API void drawLine(float x1, float y1, float x2, float y2, float width, uint32_t rgba)
{
    if (layer_record_line(x1, y1, x2, y2, width, rgba))
        return;
    runtime().overlay.add_line(x1, y1, x2, y2, width, rgba);
}

VH_API void beginMask(const uint8_t* alpha, int w, int h)
{
    if (layer_record_mask(alpha, w, h, false))
        return;
    runtime().overlay.begin_mask(alpha, w, h);
}

VH_API void endMask()
{
    if (layer_record_mask(nullptr, 0, 0, true))
        return;
    runtime().overlay.end_mask();
}

VH_API int createTexture(const char* utf8Path)
{
    if (!utf8Path || utf8Path[0] == '\0')
        return -1;
    if (std::string_view(utf8Path).starts_with("game-picture:"))
        return game_picture_texture(utf8Path + 13);
    auto& rt = runtime();
    uint32_t id = rt.overlay.register_texture(nullptr, rt.self_dir, utf8Path);
    if (id != 0u)
        return static_cast<int>(id);

    try {
        const std::string_view raw(utf8Path);
        const auto* begin = reinterpret_cast<const char8_t*>(raw.data());
        const std::filesystem::path probe(std::u8string_view(begin, raw.size()));
        if (probe.is_relative()) {
#if defined(_WIN32) && defined(_MSC_VER)
            HMODULE caller = nullptr;
            if (GetModuleHandleExW(GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS |
                                       GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
                                   reinterpret_cast<LPCWSTR>(_ReturnAddress()), &caller) &&
                caller != nullptr) {
                wchar_t caller_buf[MAX_PATH * 2]{};
                const DWORD caller_len = GetModuleFileNameW(
                    caller, caller_buf, static_cast<DWORD>(std::size(caller_buf)));
                if (caller_len > 0 && caller_len < std::size(caller_buf)) {
                    const std::filesystem::path caller_dir =
                        std::filesystem::path(caller_buf, caller_buf + caller_len).parent_path();
                    if (!caller_dir.empty() && caller_dir != rt.self_dir) {
                        id = rt.overlay.register_texture(nullptr, caller_dir, raw);
                        if (id != 0u)
                            return static_cast<int>(id);
                    }
                }
            }
#elif defined(VISE_VH_PENGVIN)
            if (const HMODULE caller = vise::compat::vh_platform::module_from_address(_ReturnAddress())) {
                const std::filesystem::path caller_dir =
                    vise::compat::vh_platform::module_path(caller).parent_path();
                if (!caller_dir.empty() && caller_dir != rt.self_dir) {
                    id = rt.overlay.register_texture(nullptr, caller_dir, raw);
                    if (id != 0u)
                        return static_cast<int>(id);
                }
            }
#endif
            if (!rt.self_dir.empty()) {
                for (const wchar_t* subdir : {L"plugins", L"mods"}) {
                    id = rt.overlay.register_texture(nullptr, rt.self_dir / subdir, raw);
                    if (id != 0u)
                        return static_cast<int>(id);
                }
            }
        }
    } catch (...) {
    }
    return -1;
}

VH_API void drawImage(int texture, float x, float y, float w, float h, float opacity)
{
    if (texture <= 0 || !std::isfinite(opacity) || opacity <= 0.0f)
        return;
    const float clamped = std::clamp(opacity, 0.0f, 1.0f);
    const uint32_t alpha = static_cast<uint32_t>(std::lround(clamped * 255.0f)) & 0xFFu;
    const uint32_t rgba = 0xFFFFFF00u | alpha;
    if (layer_record_image(static_cast<uint32_t>(texture), x, y, w, h, rgba, -1, false))
        return;
    (void)runtime().overlay.add_image(static_cast<uint32_t>(texture), x, y, w, h, rgba, -1);
}

VH_API void drawImageFrame(int texture, int frame, float x, float y, float w, float h, float opacity)
{
    if (texture <= 0 || frame < 0 || !std::isfinite(opacity) || opacity <= 0.0f)
        return;
    const float clamped = std::clamp(opacity, 0.0f, 1.0f);
    const uint32_t alpha = static_cast<uint32_t>(std::lround(clamped * 255.0f)) & 0xFFu;
    const uint32_t rgba = 0xFFFFFF00u | alpha;
    if (layer_record_image(static_cast<uint32_t>(texture), x, y, w, h, rgba, frame, false))
        return;
    (void)runtime().overlay.add_image(static_cast<uint32_t>(texture), x, y, w, h, rgba, frame);
}

VH_API void drawImageAdd(int texture, float x, float y, float w, float h, uint32_t tint)
{
    if (texture <= 0)
        return;
    if (layer_record_image(static_cast<uint32_t>(texture), x, y, w, h, tint, -1, true))
        return;
    (void)runtime().overlay.add_image_additive(static_cast<uint32_t>(texture), x, y, w, h, tint, -1);
}

VH_API void preloadTextures(const int* ids, int n)
{
    if (!ids || n <= 0)
        return;
    auto& rt = runtime();
    try {
        std::vector<std::string> paths;
        const auto limit = static_cast<int>(vise::compat::CompatOverlayState::max_textures);
        for (int i = 0; i < std::min(n, limit); ++i) {
            if (ids[i] > 0) {
                auto path = rt.overlay.texture_path(static_cast<uint32_t>(ids[i]));
                if (!path.empty())
                    paths.push_back(std::move(path));
            }
        }
        rt.raster.preload(std::move(paths));
    } catch (...) {
    }
}

VH_API void releaseTexture(int texture)
{
    if (texture <= 0)
        return;
    auto& rt = runtime();
    try {
        rt.raster.release(rt.overlay.texture_path(static_cast<uint32_t>(texture)));
        rt.overlay.release_texture(static_cast<uint32_t>(texture));
    } catch (...) {
    }
}

namespace vise::compat {
CompatOverlayState& vicehook_live_overlay() noexcept
{
    return runtime().overlay;
}
} // namespace vise::compat

VH_API void showNotification(const char* utf8)
{
    if (!utf8 || utf8[0] == '\0')
        return;
    try {
        auto& rt = runtime();
        const bool live_hint = rt.live_game.load(std::memory_order_acquire);
        const bool in_view = !live_hint || (gameInView() != FALSE);
        bool queued = false;
        {
            std::scoped_lock lock(rt.mutex);
            if (rt.services.live_game && !in_view) {
                if (rt.queued_notifications.size() == vise::compat::CompatOverlayState::max_notifications)
                    rt.queued_notifications.erase(rt.queued_notifications.begin());
                rt.queued_notifications.emplace_back(utf8);
                queued = true;
            }
        }
        if (!queued)
            rt.overlay.push_notification(utf8);
        log_to_host(VISE_LOG_INFO, std::string("[ViceHook notify] ") + utf8);
    } catch (...) {
    }
}

VH_API BOOL spawnObject(uint64_t modelKey, Vector3 pos, Object* out)
{
    if (out)
        *out = Entity{};
    if (g_in_unload_handler || modelKey == 0u || !std::isfinite(pos.x) || !std::isfinite(pos.y) ||
        !std::isfinite(pos.z))
        return FALSE;

    const auto* host = game_host();
    if (!host || !host->invoke_native)
        return FALSE;

    const uint64_t pos_xy = pack_vec3_xy(pos);
    const uint64_t pos_z = pack_vec3_z(pos);

    if (!is_live_game_session()) {
        if (!host->resolve_native_name)
            return FALSE;
        static constexpr char kNativeName[] = "OBJECT::CREATE_OBJECT";
        uint64_t hash = 0u;
        if (host->resolve_native_name(host->ctx, {kNativeName, sizeof(kNativeName) - 1u}, &hash) !=
                VISE_OK ||
            hash == 0u) {
            return FALSE;
        }

        vise_native_ctx_v1 call{};
        call.size = sizeof(call);
        call.arg_count = 4u;
        call.args[0] = modelKey;
        call.args[1] = pos_xy;
        call.args[2] = pos_z;
        call.args[3] = 1ull;
        if (host->invoke_native(host->ctx, hash, &call) != VISE_OK)
            return FALSE;

        if (call.return_count >= 2u && (call.returns[0] != 0u || call.returns[1] != 0u)) {
            if (out)
                *out = Entity{call.returns[0], call.returns[1]};
            return TRUE;
        }
        return FALSE;
    }

    if (!ensure_model_loaded_live(host, modelKey))
        return FALSE;

    vise_native_ctx_v1 create_call{};
    create_call.size = sizeof(create_call);
    create_call.arg_count = 4u;
    create_call.args[0] = modelKey;
    create_call.args[1] = pos_xy;
    create_call.args[2] = pos_z;
    create_call.args[3] = 1ull;
    if (host->invoke_native(host->ctx, vise::core::object_spawn_native_hash, &create_call) !=
        VISE_OK) {
        return FALSE;
    }
    const int32_t rc = static_cast<int32_t>(static_cast<uint32_t>(create_call.returns[0]));
    if (rc <= 0)
        return FALSE;

    for (int frame = 0; frame < 30; ++frame) {
        scriptWait(0);
        vise_native_ctx_v1 find_call{};
        find_call.size = sizeof(find_call);
        find_call.arg_count = 6u;
        find_call.args[0] = pos_xy;
        find_call.args[1] = pos_z;
        find_call.args[2] = static_cast<uint64_t>(f32_to_bits(8.0f));
        find_call.args[3] = modelKey;
        find_call.args[4] = 0ull; // mandatory unread padding cell
        find_call.args[5] = 0ull; // mission = false
        if (host->invoke_native(host->ctx, vise::natives::OBJECT::GET_CLOSEST_OBJECT_OF_TYPE,
                                &find_call) == VISE_OK &&
            find_call.return_count >= 2u) {
            const Entity found{find_call.returns[0], find_call.returns[1]};
            if (found.valid()) {
                if (out)
                    *out = found;
                return TRUE;
            }
        }
    }
    return FALSE;
}

VH_API BOOL spawnVehicle(uint64_t modelKey, Vector3 pos, float heading, Vehicle* out)
{
    if (out)
        *out = Entity{};
    if (g_in_unload_handler || modelKey == 0u || !std::isfinite(pos.x) || !std::isfinite(pos.y) ||
        !std::isfinite(pos.z) || !std::isfinite(heading)) {
        return FALSE;
    }

    const auto* host = game_host();
    if (!host || !host->invoke_native)
        return FALSE;

    const uint64_t pos_xy = pack_vec3_xy(pos);
    const uint64_t pos_z = pack_vec3_z(pos);

    if (!is_live_game_session()) {
        vise_native_ctx_v1 call{};
        call.size = sizeof(call);
        call.arg_count = vise::core::vehicle_create_native_args;
        call.args[0] = modelKey;
        call.args[1] = pos_xy;
        call.args[2] = pos_z;
        call.args[3] = static_cast<uint64_t>(f32_to_bits(heading));

        if (host->invoke_native(host->ctx, vise::core::vehicle_create_native_hash, &call) !=
            VISE_OK) {
            return FALSE;
        }

        const int32_t rc = static_cast<int32_t>(static_cast<uint32_t>(call.returns[0]));
        if (rc <= 0)
            return FALSE;
        if (out && call.return_count >= 2u)
            *out = Entity{call.returns[0], call.returns[1]};
        return TRUE;
    }

    if (!ensure_model_loaded_live(host, modelKey))
        return FALSE;

    int32_t rc = 0;
    for (int attempt = 0; attempt < 10; ++attempt) {
        vise_native_ctx_v1 create_call{};
        create_call.size = sizeof(create_call);
        create_call.arg_count = vise::core::vehicle_create_native_args;
        create_call.args[0] = modelKey;
        create_call.args[1] = pos_xy;
        create_call.args[2] = pos_z;
        create_call.args[3] = static_cast<uint64_t>(f32_to_bits(heading));
        if (host->invoke_native(host->ctx, vise::core::vehicle_create_native_hash, &create_call) !=
            VISE_OK) {
            return FALSE;
        }
        rc = static_cast<int32_t>(static_cast<uint32_t>(create_call.returns[0]));
        if (rc > 0 || rc < 0)
            break;
        scriptWait(0);
    }
    if (rc <= 0)
        return FALSE;

    for (int frame = 0; frame < 40; ++frame) {
        scriptWait(0);
        vise_native_ctx_v1 find_call{};
        find_call.size = sizeof(find_call);
        find_call.arg_count = 5u;
        find_call.args[0] = pos_xy;
        find_call.args[1] = pos_z;
        find_call.args[2] = static_cast<uint64_t>(f32_to_bits(12.0f));
        find_call.args[3] = modelKey;
        find_call.args[4] = 71ull;
        if (host->invoke_native(host->ctx, vise::natives::VEHICLE::GET_CLOSEST_VEHICLE,
                                &find_call) == VISE_OK &&
            find_call.return_count >= 2u) {
            const Entity found{find_call.returns[0], find_call.returns[1]};
            if (found.valid()) {
                if (out)
                    *out = found;
                return TRUE;
            }
        }
    }
    return FALSE;
}

void reveal_spawned_ped(const vise_host_api_v1* host, uint64_t handle_a, uint64_t handle_b) noexcept
{
    if (!host || !host->invoke_native || (handle_a == 0u && handle_b == 0u))
        return;
    vise_native_ctx_v1 call{};
    call.size = sizeof(call);
    call.arg_count = 3u;
    call.args[0] = handle_a;
    call.args[1] = handle_b;
    call.args[2] = 1ull; // visible = true
    if (host->invoke_native(host->ctx, vise::natives::ENTITY::SET_ENTITY_VISIBLE, &call) != VISE_OK) {
        log_to_host(VISE_LOG_WARN, "[ViceHook] spawnPed SET_ENTITY_VISIBLE failed");
    }
}

VH_API BOOL spawnPed(uint64_t modelKey, Vector3 pos, float heading, Ped* out)
{
    if (out)
        *out = Entity{};
    if (g_in_unload_handler || modelKey == 0u || !std::isfinite(pos.x) || !std::isfinite(pos.y) ||
        !std::isfinite(pos.z) || !std::isfinite(heading)) {
        return FALSE;
    }

    const auto* host = game_host();
    if (!host || !host->invoke_native)
        return FALSE;

    const uint64_t pos_xy = pack_vec3_xy(pos);
    const uint64_t pos_z = pack_vec3_z(pos);

    if (!is_live_game_session()) {
        vise_native_ctx_v1 call{};
        call.size = sizeof(call);
        call.arg_count = vise::core::ped_spawn_native_args;
        call.args[0] = modelKey;
        call.args[1] = pos_xy;
        call.args[2] = pos_z;
        call.args[3] = static_cast<uint64_t>(f32_to_bits(heading));

        if (host->invoke_native(host->ctx, vise::core::ped_spawn_native_hash, &call) != VISE_OK)
            return FALSE;
        if (call.returns[0] == 0u)
            return FALSE;
        if (call.return_count >= 2u) {
            reveal_spawned_ped(host, call.returns[0], call.returns[1]);
            if (out)
                *out = Entity{call.returns[0], call.returns[1]};
        }
        return TRUE;
    }

    if (!ensure_model_loaded_live(host, modelKey))
        return FALSE;

    vise_native_ctx_v1 create_call{};
    create_call.size = sizeof(create_call);
    create_call.arg_count = vise::core::ped_spawn_native_args;
    create_call.args[0] = modelKey;
    create_call.args[1] = pos_xy;
    create_call.args[2] = pos_z;
    create_call.args[3] = static_cast<uint64_t>(f32_to_bits(heading));
    if (host->invoke_native(host->ctx, vise::core::ped_spawn_native_hash, &create_call) != VISE_OK)
        return FALSE;
    const int32_t rc = static_cast<int32_t>(static_cast<uint32_t>(create_call.returns[0]));
    if (rc <= 0)
        return FALSE;

    for (int frame = 0; frame < 40; ++frame) {
        scriptWait(0);
        alignas(16) Entity found{};
        vise_native_ctx_v1 find_call{};
        find_call.size = sizeof(find_call);
        find_call.arg_count = 10u;
        find_call.args[0] = pos_xy;
        find_call.args[1] = pos_z;
        find_call.args[2] = static_cast<uint64_t>(f32_to_bits(10.0f));
        find_call.args[3] = 1ull;
        find_call.args[4] = 1ull;
        find_call.args[5] = reinterpret_cast<uint64_t>(&found);
        find_call.args[6] = 0ull;
        find_call.args[7] = 0ull;
        find_call.args[8] = static_cast<uint64_t>(static_cast<int64_t>(-1));
        find_call.args[9] = 0ull;
        if (host->invoke_native(host->ctx, vise::natives::PED::GET_CLOSEST_PED, &find_call) ==
                VISE_OK &&
            find_call.return_count >= 1u && find_call.returns[0] != 0u && found.valid()) {
            vise_native_ctx_v1 model_call{};
            model_call.size = sizeof(model_call);
            model_call.arg_count = 2u;
            model_call.args[0] = found.a;
            model_call.args[1] = found.b;
            if (host->invoke_native(host->ctx, vise::natives::ENTITY::GET_ENTITY_MODEL,
                                    &model_call) == VISE_OK &&
                model_call.return_count >= 1u && model_call.returns[0] == modelKey) {
                reveal_spawned_ped(host, found.a, found.b);
                if (out)
                    *out = found;
                return TRUE;
            }
        }
    }
    return FALSE;
}

VH_API BOOL giveWeapon(Ped ped, uint32_t weaponKey)
{
    if (g_in_unload_handler || !ped.valid() || weaponKey == 0u)
        return FALSE;

    const auto* host = game_host();
    if (!host || !host->resolve_native_name || !host->invoke_native)
        return FALSE;

    static constexpr char kNativeName[] = "WEAPON::GIVE_WEAPON_TO_PED";
    uint64_t hash = 0u;
    if (host->resolve_native_name(host->ctx, {kNativeName, sizeof(kNativeName) - 1u}, &hash) !=
            VISE_OK ||
        hash == 0u) {
        return FALSE;
    }

    vise_native_ctx_v1 call{};
    call.size = sizeof(call);
    call.arg_count = 5u;
    call.args[0] = ped.a;
    call.args[1] = ped.b;
    call.args[2] = weaponKey;
    call.args[3] = 250u;
    call.args[4] = 1u;
    return host->invoke_native(host->ctx, hash, &call) == VISE_OK ? TRUE : FALSE;
}

VH_API BOOL addStoryCash(void)
{
    const auto* host = game_host();
    if (!host || !host->invoke_native)
        return FALSE;

    vise_native_ctx_v1 call{};
    call.size = sizeof(call);
    call.arg_count = vise::core::cash_native_args;
    call.args[0] = kWalletPathset;
    call.args[1] = static_cast<uint64_t>(kStoryCashDelta);
    if (host->invoke_native(host->ctx, vise::core::cash_native_hash, &call) != VISE_OK)
        return FALSE;
    return static_cast<int64_t>(call.returns[0]) >= 0 ? TRUE : FALSE;
}

VH_API int flowRun(const char* line, char* out, int cap)
{
    auto& rt = runtime();
    const vise_host_api_v1* host = nullptr;
    vise_vh_compat_services_v1 services{};
    {
        std::scoped_lock lock(rt.mutex);
        if (on_script_fiber(rt)) {
            host = rt.host;
            services = rt.services;
        }
    }

    try {
        int result = 0;
        std::string output;
        if (!host)
            output = "error: flowRun requires a ViceHook script fiber";
        else if (!gameStoryKnown())
            output = "error: flow only knows build 1.0.2.1";
        else
            result = rt.flow.run(*host, services, line ? line : "", output);
        copy_text(output, out, cap);
        if (!result)
            log_to_host(VISE_LOG_WARN, output);
        return result;
    } catch (...) {
        copy_text("error: flow command failed", out, cap);
        log_to_host(VISE_LOG_ERROR, "[ViceHook] flow command failed");
        return 0;
    }
}

VH_API uint32_t getGameVersion(void)
{
    const vise_host_api_v1* host = nullptr;
    {
        auto& rt = runtime();
        std::scoped_lock lock(rt.mutex);
        if (rt.hinted_image)
            return rt.hinted_timestamp;
        host = rt.host;
    }
    if (!host || !host->target_image)
        return 0u;
    vise_target_image_info_v1 info{};
    info.size = sizeof(info);
    if (host->target_image(host->ctx, &info) != VISE_OK)
        return 0u;
    return info.coff_timestamp;
}

VH_API uint32_t getHookVersion(void)
{
    return kCompatHookVersion;
}

VH_API void logLine(const char* utf8)
{
    if (!utf8)
        return;
    try {
        log_to_host(VISE_LOG_INFO, std::string("[ViceHook] ") + utf8);
    } catch (...) {
    }
}

VH_API void* getGameBase(void)
{
    const vise_host_api_v1* host = nullptr;
    {
        auto& rt = runtime();
        std::scoped_lock lock(rt.mutex);
        if (rt.hinted_image)
            return rt.hinted_image;
        host = rt.host;
    }
    if (!host || !host->target_image)
        return nullptr;
    vise_target_image_info_v1 info{};
    info.size = sizeof(info);
    if (host->target_image(host->ctx, &info) != VISE_OK || info.base_address == 0u)
        return nullptr;
    return reinterpret_cast<void*>(static_cast<uintptr_t>(info.base_address));
}

VH_API void blockGameKey(int vk)
{
    auto& rt = runtime();
    if (vk <= 0 || static_cast<size_t>(vk) >= rt.blocked_keys.size())
        return;
    ensure_keyboard_hooks();
    rt.blocked_keys[static_cast<size_t>(vk)].store(true, std::memory_order_relaxed);
    rt.keyboard_block_armed_ms.store(GetTickCount64(), std::memory_order_release);
}

namespace {

namespace vehicle_native = vise::natives::VEHICLE;

bool invoke_game(uint64_t hash, std::initializer_list<uint64_t> args, uint64_t* result = nullptr)
{
    const auto* host = game_host();
    if (!host || !host->invoke_native)
        return false;
    vise_native_ctx_v1 call{};
    call.size = sizeof(call);
    call.arg_count = static_cast<uint32_t>(args.size());
    std::copy(args.begin(), args.end(), call.args);
    if (host->invoke_native(host->ctx, hash, &call) != VISE_OK)
        return false;
    if (result) {
        if (!call.return_count)
            return false;
        *result = call.returns[0];
    }
    return true;
}

bool is_vehicle(Vehicle vehicle)
{
    uint64_t result = 0;
    return vehicle.valid() &&
        invoke_game(vise::natives::ENTITY::IS_ENTITY_A_VEHICLE, {vehicle.a, vehicle.b}, &result) &&
        result != 0;
}

int live_vehicle_parts(uintptr_t base, Vehicle vehicle, uint32_t* out, int cap) noexcept
{
#ifdef _MSC_VER
    // Both helpers are from the verified 1.0.2.1 vehicle ECS path. The
    // component owns an array of pointers to installed catalog entries.
    constexpr uintptr_t resolve_vehicle = 0x00D35050u;
    constexpr uintptr_t get_mod_component = 0x04E68150u;
    alignas(16) const Vehicle reference = vehicle;
    __try {
        const auto resolve = reinterpret_cast<uintptr_t (*)(const Vehicle*)>(base + resolve_vehicle);
        const auto component = reinterpret_cast<uintptr_t (*)(uint32_t)>(base + get_mod_component);
        const uintptr_t entity = resolve(&reference);
        if (!entity)
            return -1;
        const auto id = *reinterpret_cast<const uint32_t*>(entity + 0x9Cu);
        const uintptr_t mods = component(id);
        if (!mods)
            return -1;
        return vise::compat::vehicle_parts_snapshot(mods, out, cap);
    } __except (EXCEPTION_EXECUTE_HANDLER) {
        return -1;
    }
#elif defined(VISE_VH_PENGVIN)
    // The same two title functions and fields, called with the title's calling convention.
    constexpr uintptr_t resolve_vehicle = 0x00D35050u;
    constexpr uintptr_t get_mod_component = 0x04E68150u;
    alignas(16) const Vehicle reference = vehicle;
    int written = -1;
    const bool clean = vise::compat::vh_platform::guarded_call([&]() {
        using ResolveFn = uintptr_t(VISE_GAME_CALL*)(const Vehicle*);
        using ComponentFn = uintptr_t(VISE_GAME_CALL*)(uint32_t);
        const auto resolve = reinterpret_cast<ResolveFn>(base + resolve_vehicle);
        const auto component = reinterpret_cast<ComponentFn>(base + get_mod_component);
        const uintptr_t entity = resolve(&reference);
        if (!entity)
            return;
        const auto id = *reinterpret_cast<const uint32_t*>(entity + 0x9Cu);
        const uintptr_t mods = component(id);
        if (!mods)
            return;
        written = vise::compat::vehicle_parts_snapshot(mods, out, cap);
    });
    return clean ? written : -1;
#else
    (void)base;
    (void)vehicle;
    (void)cap;
    (void)out;
    return -1;
#endif
}

vise_vh_compat_services_v1 get_services()
{
    auto& rt = runtime();
    std::scoped_lock lock(rt.mutex);
    return rt.services;
}

BOOL change_vehicle_part(Vehicle vehicle, uint32_t part, bool add)
{
    uint64_t slot = 0;
    if (!part || !native_on_script_fiber() || !is_vehicle(vehicle) ||
        !invoke_game(vehicle_native::_GET_VEHICLE_MOD_ITEM_SLOT, {part}, &slot) ||
        !slot || static_cast<uint32_t>(slot) == UINT32_MAX)
        return FALSE;
    const bool changed = add
        ? invoke_game(vehicle_native::_ADD_MOD_ITEM_TO_VEHICLE, {vehicle.a, vehicle.b, part, 0})
        : invoke_game(vehicle_native::_REMOVE_MOD_ITEM_FROM_VEHICLE, {vehicle.a, vehicle.b, part});
    return changed ? TRUE : FALSE;
}

} // namespace

VH_API int getVehicleParts(Vehicle vehicle, uint32_t* out, int cap)
{
    if (cap < 0 || (cap && !out) || !native_on_script_fiber() || !is_vehicle(vehicle))
        return -1;
    const auto services = get_services();
    if (services.vehicle_parts)
        return services.vehicle_parts(services.ctx, vehicle.a, vehicle.b, out, cap);
    const uintptr_t base = reinterpret_cast<uintptr_t>(getGameBase());
    const int count = services.live_game && getGameVersion() == kStoryBuild && base
        ? live_vehicle_parts(base, vehicle, out, cap) : -1;
    if (count < 0)
        log_to_host(VISE_LOG_WARN, "[ViceHook] installed vehicle parts unavailable");
    return count;
}

VH_API int phoneReminders(VhPhoneReminder* out, int cap)
{
    if (cap < 0 || (cap && !out))
        return -1;
    const auto services = get_services();
    return services.phone_reminders ? services.phone_reminders(services.ctx, out, cap) : -1;
}

VH_API int animSceneMake(uint32_t scene, const float* origin)
{
    if (!native_on_script_fiber())
        return 0;
    auto& rt = runtime();
    HMODULE owner{};
    {
        std::scoped_lock lock(rt.mutex);
#if defined(_WIN32) && defined(_MSC_VER)
        owner = current_script_module(rt, _ReturnAddress());
#else
        owner = current_script_module(rt, nullptr);
#endif
    }
    return owner ? vise::compat::make_scene(get_services(), owner, scene, origin) : 0;
}

VH_API int vehicleModFits(Vehicle vehicle, uint32_t part)
{
    uint64_t model = 0;
    if (!native_on_script_fiber() || !is_vehicle(vehicle) ||
        !invoke_game(vise::natives::ENTITY::GET_ENTITY_MODEL, {vehicle.a, vehicle.b}, &model) || !model)
        return -1;

    // Like ViceHook, report unknown while the versioned catalogue loads.
    try {
        auto& rt = runtime();
        std::shared_future<vise::compat::PartCatalog> catalog;
        {
            std::unique_lock lock(rt.mutex);
            if (!rt.parts.valid()) {
                lock.unlock();
                const auto build = getGameVersion();
                lock.lock();
                if (!rt.parts.valid() && rt.host)
                    rt.parts = std::async(std::launch::async, vise::compat::read_part_catalog, build).share();
            }
            catalog = rt.parts;
        }
        if (catalog.wait_for(std::chrono::seconds(0)) != std::future_status::ready)
            return -1;
        const auto& parts = catalog.get();
        const auto it = parts.find(part);
        if (it == parts.end())
            return -1;
        const auto& models = it->second;
        return models.empty() || std::ranges::find(models, model) != models.end() ? 1 : 0;
    } catch (...) {
        return -1;
    }
}

VH_API BOOL addVehiclePart(Vehicle vehicle, uint32_t part)
{
    return change_vehicle_part(vehicle, part, true);
}

VH_API BOOL removeVehiclePart(Vehicle vehicle, uint32_t part)
{
    return change_vehicle_part(vehicle, part, false);
}

VH_API uint32_t holdGameSaves(DWORD ms)
{
    const auto services = get_services();
    if (!g_in_on_load && services.hold_saves)
        return services.hold_saves(services.ctx, ms);
    log_to_host(VISE_LOG_WARN, "[ViceHook] game save interception is unavailable");
    return UINT32_MAX;
}

VH_API void dropHeldSaves(uint32_t bits)
{
    const auto services = get_services();
    if (!g_in_on_load && services.drop_saves)
        services.drop_saves(services.ctx, bits & 7u);
}

VH_API int autosaveRunning(void)
{
    const auto services = get_services();
    return !g_in_on_load && services.autosave_running ? services.autosave_running(services.ctx) : -1;
}

VH_API bool gameStoryKnown(void)
{
    return getGameVersion() == kStoryBuild;
}

VH_API int getGameBuildName(char* out, int cap)
{
    return copy_text(gameStoryKnown() ? "Xbox Series 1.0.2.1" : "", out, cap);
}

VH_API int getNativeCount(void)
{
    auto& rt = runtime();
    std::scoped_lock lock(rt.mutex);
    return rt.services.native_count ? rt.services.native_count(rt.services.ctx) : 0;
}

VH_API int getLayerName(char* out, int cap)
{
    auto& rt = runtime();
    std::scoped_lock lock(rt.mutex);
    return copy_text(rt.layer, out, cap);
}

VH_API int getLogPath(char* out, int cap)
{
    auto& rt = runtime();
    std::scoped_lock lock(rt.mutex);
    return copy_text(rt.log_path, out, cap);
}

VH_API int getPatterns(char* out, int cap)
{
    auto& rt = runtime();
    std::scoped_lock lock(rt.mutex);
    return copy_text(rt.patterns.empty() ? "VISE engine pattern inventory unavailable" : rt.patterns,
                     out, cap);
}

VH_API int getHookBuild(char* out, int cap)
{
    return copy_text("0.38.0 dev " VISE_VH_REVISION " (VISE)", out, cap);
}

VH_API void pluginsReload(void)
{
    requestPluginReload();
}

VH_API void requestPluginReload(void)
{
    auto& rt = runtime();
    std::scoped_lock lock(rt.mutex);
    if (rt.services.wake_reload_worker && !rt.reload_queued && !rt.reloading) {
        rt.reload_queued = true;
        rt.services.wake_reload_worker(rt.services.ctx);
    }
}

VH_API int getPluginCount(void)
{
    auto& rt = runtime();
    std::scoped_lock lock(rt.mutex);
    return static_cast<int>(rt.plugins.size());
}

VH_API int getPluginInfo(int index, char* name, int cap, uint32_t* error)
{
    auto& rt = runtime();
    std::scoped_lock lock(rt.mutex);
    if (index < 0 || static_cast<size_t>(index) >= rt.plugins.size())
        return -1;
    const auto& plugin = rt.plugins[index];
    if (error)
        *error = plugin.second;
    return copy_text(plugin.first, name, cap);
}

VH_API int getHookKey(int which)
{
    if (which < 0 || which >= VH_KEY_COUNT)
        return -1;
    auto& rt = runtime();
    std::scoped_lock lock(rt.mutex);
    return rt.hook_keys[which];
}

VH_API BOOL setHookKey(int which, int vk)
{
    if (which < 0 || which >= VH_KEY_COUNT || !valid_hook_key(vk))
        return FALSE;
    if (which == VH_KEY_CONSOLE)
        return vk == 0 ? TRUE : FALSE;
    if (vk == VK_OEM_3)
        return FALSE;
    auto& rt = runtime();
    std::scoped_lock lock(rt.mutex);
    if (vk && rt.hook_keys[1 - which] == vk)
        return FALSE;
    try {
        const auto ini = rt.self_dir / L"ViceHook.ini";
        if (!WritePrivateProfileStringW(L"keys", kHookKeyNames[which], std::to_wstring(vk).c_str(),
                                        ini.c_str()))
            return FALSE;
        rt.hook_keys[which] = vk;
        return TRUE;
    } catch (...) {
        return FALSE;
    }
}

VH_API void setPerfLog(BOOL on)
{
    auto& rt = runtime();
    std::scoped_lock lock(rt.mutex);
    if (rt.perf_log != (on != FALSE)) {
        rt.perf_log = on != FALSE;
        rt.perf_since = std::chrono::steady_clock::now();
        rt.perf_ticks = {};
        rt.perf_frames = 0;
    }
}

#ifdef VISE_VH_PENGVIN
VH_API BOOL gameInView(void)
{
    return vise::compat::vh_platform::game_in_view() ? TRUE : FALSE;
}
#else
namespace {

constexpr uint64_t kGameViewRefreshMs = 250u;
constexpr uint64_t kGameViewEnumRefreshMs = 1000u;
constexpr uint32_t kGameViewMaxOccluderWalk = 128u;

struct GameViewCache {
    SRWLOCK refresh_lock = SRWLOCK_INIT;
    std::atomic<HWND> game_hwnd{nullptr};
    std::atomic<HWND> last_foreground{nullptr};
    std::atomic<uint64_t> last_check_ms{0u};
    std::atomic<uint64_t> last_enum_ms{0u};
    std::atomic<bool> last_result{false};
};

GameViewCache& game_view_cache() noexcept
{
    static GameViewCache cache;
    return cache;
}

bool is_candidate_game_window(HWND hwnd, DWORD self_pid, RECT* out_rect) noexcept
{
    if (!hwnd || !IsWindow(hwnd))
        return false;
    DWORD pid = 0u;
    if (!GetWindowThreadProcessId(hwnd, &pid) || pid != self_pid)
        return false;
    if (!IsWindowVisible(hwnd) || IsIconic(hwnd))
        return false;
    const LONG_PTR ex_style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
    if ((ex_style & WS_EX_TOOLWINDOW) != 0)
        return false;
    RECT rc{};
    if (!GetWindowRect(hwnd, &rc))
        return false;
    const int64_t w = static_cast<int64_t>(rc.right) - static_cast<int64_t>(rc.left);
    const int64_t h = static_cast<int64_t>(rc.bottom) - static_cast<int64_t>(rc.top);
    if (w < 64 || h < 64)
        return false;
    if (out_rect)
        *out_rect = rc;
    return true;
}

bool is_opaque_occluder(HWND hwnd) noexcept
{
    if (!IsWindowVisible(hwnd) || IsIconic(hwnd))
        return false;
    const LONG_PTR ex_style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
    if (ex_style & WS_EX_LAYERED) {
        if (ex_style & WS_EX_TRANSPARENT)
            return false;
        BYTE alpha = 255u;
        DWORD flags = 0u;
        if (GetLayeredWindowAttributes(hwnd, nullptr, &alpha, &flags) &&
            (flags & LWA_ALPHA) != 0u && alpha < 255u) {
            return false;
        }
    }
    return true;
}

} // namespace

VH_API BOOL gameInView(void)
{
    const DWORD self_pid = GetCurrentProcessId();
    const HWND foreground = GetForegroundWindow();
    auto& cache = game_view_cache();
    DWORD fg_pid = 0u;
    if (foreground != nullptr && GetWindowThreadProcessId(foreground, &fg_pid) && fg_pid == self_pid) {
        if (cache.game_hwnd.load(std::memory_order_relaxed) != foreground &&
            is_candidate_game_window(foreground, self_pid, nullptr)) {
            cache.game_hwnd.store(foreground, std::memory_order_relaxed);
        }
        return TRUE;
    }

    const uint64_t now_ms = GetTickCount64();
    const uint64_t last_ms = cache.last_check_ms.load(std::memory_order_acquire);
    if (last_ms != 0u &&
        foreground == cache.last_foreground.load(std::memory_order_relaxed) &&
        now_ms - last_ms < kGameViewRefreshMs) {
        return cache.last_result.load(std::memory_order_relaxed) ? TRUE : FALSE;
    }

    AcquireSRWLockExclusive(&cache.refresh_lock);
    struct UnlockGuard {
        SRWLOCK& lock;
        ~UnlockGuard() noexcept { ReleaseSRWLockExclusive(&lock); }
    } unlock{cache.refresh_lock};

    const uint64_t locked_last_ms = cache.last_check_ms.load(std::memory_order_relaxed);
    if (locked_last_ms != 0u &&
        foreground == cache.last_foreground.load(std::memory_order_relaxed) &&
        now_ms - locked_last_ms < kGameViewRefreshMs) {
        return cache.last_result.load(std::memory_order_relaxed) ? TRUE : FALSE;
    }

    HWND game_hwnd = cache.game_hwnd.load(std::memory_order_relaxed);
    RECT game_rect{};
    if (!is_candidate_game_window(game_hwnd, self_pid, &game_rect)) {
        game_hwnd = nullptr;
        const uint64_t last_enum = cache.last_enum_ms.load(std::memory_order_relaxed);
        if (last_enum == 0u || now_ms - last_enum >= kGameViewEnumRefreshMs) {
            struct GameWindowSearch {
                DWORD pid = 0u;
                HWND best = nullptr;
                RECT best_rect{};
                int64_t best_area = 0;
            } search{self_pid};

            (void)EnumWindows(
                [](HWND hwnd, LPARAM lparam) -> BOOL {
                    auto& st = *reinterpret_cast<GameWindowSearch*>(lparam);
                    RECT rc{};
                    if (!is_candidate_game_window(hwnd, st.pid, &rc))
                        return TRUE;
                    const int64_t w = static_cast<int64_t>(rc.right) - static_cast<int64_t>(rc.left);
                    const int64_t h = static_cast<int64_t>(rc.bottom) - static_cast<int64_t>(rc.top);
                    const int64_t area = w * h;
                    if (area > st.best_area) {
                        st.best = hwnd;
                        st.best_rect = rc;
                        st.best_area = area;
                    }
                    return TRUE;
                },
                reinterpret_cast<LPARAM>(&search));

            cache.last_enum_ms.store(now_ms, std::memory_order_relaxed);
            game_hwnd = search.best;
            game_rect = search.best_rect;
            cache.game_hwnd.store(game_hwnd, std::memory_order_relaxed);
        }
    }

    bool visible = false;
    if (game_hwnd != nullptr) {
        visible = true;
        uint32_t walked = 0u;
        for (HWND above = GetWindow(game_hwnd, GW_HWNDPREV);
             above != nullptr && walked < kGameViewMaxOccluderWalk;
             above = GetWindow(above, GW_HWNDPREV), ++walked) {
            DWORD above_pid = 0u;
            if (GetWindowThreadProcessId(above, &above_pid) && above_pid == self_pid)
                continue;
            if (!is_opaque_occluder(above))
                continue;
            RECT above_rc{};
            if (!GetWindowRect(above, &above_rc))
                continue;
            if (above_rc.right <= above_rc.left || above_rc.bottom <= above_rc.top)
                continue;
            RECT overlap{};
            if (IntersectRect(&overlap, &game_rect, &above_rc)) {
                visible = false;
                break;
            }
        }
    }

    cache.last_foreground.store(foreground, std::memory_order_relaxed);
    cache.last_result.store(visible, std::memory_order_relaxed);
    cache.last_check_ms.store(now_ms, std::memory_order_release);
    return visible ? TRUE : FALSE;
}
#endif // VISE_VH_PENGVIN

namespace {

vise_status_t invoke_game_status(uint64_t hash, std::initializer_list<uint64_t> args,
                                 vise_native_ctx_v1& call) noexcept
{
    const auto* host = game_host();
    if (!host || !host->invoke_native)
        return VISE_ERR_UNAVAILABLE;
    call = {};
    call.size = sizeof(call);
    call.arg_count = static_cast<uint32_t>(args.size());
    std::copy(args.begin(), args.end(), call.args);
    return host->invoke_native(host->ctx, hash, &call);
}

bool invoke_game_ctx(uint64_t hash, std::initializer_list<uint64_t> args, vise_native_ctx_v1& call) noexcept
{
    return invoke_game_status(hash, args, call) == VISE_OK;
}

float bits_to_f32(uint32_t bits) noexcept
{
    float value = 0.0f;
    std::memcpy(&value, &bits, sizeof(value));
    return value;
}

Vector3 unpack_vec3(uint64_t xy, uint64_t zw) noexcept
{
    return Vector3{
        bits_to_f32(static_cast<uint32_t>(xy & 0xFFFFFFFFu)),
        bits_to_f32(static_cast<uint32_t>((xy >> 32u) & 0xFFFFFFFFu)),
        bits_to_f32(static_cast<uint32_t>(zw & 0xFFFFFFFFu)),
        0.0f};
}

bool finite_vec3(Vector3 pos) noexcept
{
    return std::isfinite(pos.x) && std::isfinite(pos.y) && std::isfinite(pos.z);
}

bool fetch_gameui_api(const vise_vh_compat_services_v1& services, vise_gameui_api_v1& out) noexcept
{
    out = {};
    int ok = 0;
    if (services.get_gameui_api) {
        ok = services.get_gameui_api(services.ctx, &out, static_cast<uint32_t>(sizeof(out)));
#ifndef VISE_VH_PENGVIN // the port always fills get_gameui_api
    } else if (const HMODULE core_mod = GetModuleHandleW(L"vise_core.dll")) {
        using GetGameUiFn = int (VISE_CALL*)(void*, uint32_t);
        const auto fn = reinterpret_cast<GetGameUiFn>(
            reinterpret_cast<void*>(GetProcAddress(core_mod, "vise_core_get_gameui_api")));
        if (fn)
            ok = fn(&out, static_cast<uint32_t>(sizeof(out)));
#endif
    }
    constexpr uint32_t kMinPhoneApiSize =
        static_cast<uint32_t>(offsetof(vise_gameui_api_v1, phone_app_remove) +
                              sizeof(out.phone_app_remove));
    return ok != 0 && out.size >= kMinPhoneApiSize && out.phone_app_add && out.phone_app_remove;
}

bool query_live_window_client_size(float& out_w, float& out_h) noexcept
{
#ifdef VISE_VH_PENGVIN
    return vise::compat::vh_platform::window_client_size(out_w, out_h);
#else
    const DWORD self_pid = GetCurrentProcessId();
    auto& cache = game_view_cache();
    HWND best = cache.game_hwnd.load(std::memory_order_relaxed);
    if (!is_candidate_game_window(best, self_pid, nullptr)) {
        struct Search {
            DWORD pid = 0u;
            HWND best = nullptr;
            int64_t best_area = 0;
        } search{self_pid};

        (void)EnumWindows(
            [](HWND hwnd, LPARAM lparam) -> BOOL {
                auto& st = *reinterpret_cast<Search*>(lparam);
                if (!is_candidate_game_window(hwnd, st.pid, nullptr))
                    return TRUE;
                RECT rc{};
                if (!GetClientRect(hwnd, &rc))
                    return TRUE;
                const int64_t w = static_cast<int64_t>(rc.right) - static_cast<int64_t>(rc.left);
                const int64_t h = static_cast<int64_t>(rc.bottom) - static_cast<int64_t>(rc.top);
                if (w < 64 || h < 64)
                    return TRUE;
                if (w * h > st.best_area) {
                    st.best = hwnd;
                    st.best_area = w * h;
                }
                return TRUE;
            },
            reinterpret_cast<LPARAM>(&search));
        best = search.best;
        if (best)
            cache.game_hwnd.store(best, std::memory_order_relaxed);
    }

    if (!best)
        return false;
    RECT client{};
    if (!GetClientRect(best, &client))
        return false;
    const int cw = client.right - client.left;
    const int ch = client.bottom - client.top;
    if (cw < 1 || ch < 1)
        return false;
    out_w = static_cast<float>(cw);
    out_h = static_cast<float>(ch);
    return true;
#endif
}

bool invoke_unload_handler_seh(void (*handler)(void)) noexcept
{
#ifdef VISE_VH_PENGVIN
    return vise::compat::vh_platform::guarded_call([&]() { handler(); });
#endif
#ifdef _MSC_VER
    __try {
#endif
        handler();
        return true;
#ifdef _MSC_VER
    } __except (EXCEPTION_EXECUTE_HANDLER) {
        return false;
    }
#endif
}

void run_unload_handlers(std::vector<UnloadHandlerRecord>& handlers) noexcept
{
    if (handlers.empty())
        return;
    struct UnloadGuard {
        bool previous;
        UnloadGuard() noexcept : previous(g_in_unload_handler) { g_in_unload_handler = true; }
        ~UnloadGuard() noexcept { g_in_unload_handler = previous; }
    } guard;

    for (const auto& record : handlers) {
        if (!record.handler)
            continue;
        bool ok = false;
        try {
            ok = invoke_unload_handler_seh(record.handler);
        } catch (...) {
            ok = false;
        }
        if (!ok)
            log_to_host(VISE_LOG_ERROR, "[ViceHook] unload handler faulted");
    }
    handlers.clear();
}

void drain_pending_removals(ViceHookRuntime& rt) noexcept
{
    std::vector<int> blips;
    std::vector<uint32_t> phones;
    vise_vh_compat_services_v1 services{};
    {
        std::scoped_lock lock(rt.mutex);
        if (!rt.host)
            return;
        blips.swap(rt.pending_blip_removals);
        phones.swap(rt.pending_phone_removals);
        services = rt.services;
    }

    for (const int blip_id : blips) {
        if (blip_id == 0)
            continue;
        uint64_t cell = static_cast<uint32_t>(blip_id);
        vise_native_ctx_v1 remove_call{};
        (void)invoke_game_status(vise::natives::MAP::REMOVE_BLIP,
                                 {reinterpret_cast<uint64_t>(&cell)}, remove_call);
    }

    if (!phones.empty()) {
        vise_gameui_api_v1 api{};
        if (fetch_gameui_api(services, api)) {
            for (const uint32_t vise_id : phones) {
                if (vise_id != 0u)
                    (void)api.phone_app_remove(api.ctx, vise_id);
            }
        }
    }
}

void update_following_markers(ViceHookRuntime& rt) noexcept
{
    std::vector<MapMarkerRecord> following;
    {
        std::scoped_lock lock(rt.mutex);
        if (!rt.host || rt.map_markers.empty())
            return;
        try {
            for (const auto& marker : rt.map_markers) {
                if (marker.following)
                    following.push_back(marker);
            }
        } catch (...) {
            return;
        }
    }
    if (following.empty())
        return;

    std::vector<int> stop_following;
    for (const auto& marker : following) {
        vise_native_ctx_v1 exists_call{};
        if (!invoke_game_ctx(vise::natives::ENTITY::DOES_ENTITY_EXIST,
                             {marker.entity.a, marker.entity.b}, exists_call) ||
            exists_call.return_count < 1u || exists_call.returns[0] == 0u) {
            try {
                stop_following.push_back(marker.id);
            } catch (...) {
            }
            continue;
        }
        vise_native_ctx_v1 pos_call{};
        if (!invoke_game_ctx(vise::natives::ENTITY::GET_ENTITY_COORDS,
                             {marker.entity.a, marker.entity.b, 0ull}, pos_call) ||
            pos_call.return_count < 2u) {
            continue;
        }
        const Vector3 pos = unpack_vec3(pos_call.returns[0], pos_call.returns[1]);
        if (!finite_vec3(pos))
            continue;
        vise_native_ctx_v1 move_call{};
        (void)invoke_game_ctx(vise::natives::MAP::SET_BLIP_COORDS,
                              {static_cast<uint64_t>(static_cast<uint32_t>(marker.id)),
                               pack_vec3_xy(pos), pack_vec3_z(pos)},
                              move_call);
    }

    if (!stop_following.empty()) {
        std::scoped_lock lock(rt.mutex);
        for (const int id : stop_following) {
            for (auto& marker : rt.map_markers) {
                if (marker.id == id) {
                    marker.following = false;
                    marker.entity = {};
                }
            }
        }
    }
}

void refresh_phone_apps_shown(ViceHookRuntime& rt) noexcept
{
    vise_vh_compat_services_v1 services{};
    {
        std::scoped_lock lock(rt.mutex);
        if (!rt.host || rt.phone_apps.empty())
            return;
        services = rt.services;
    }

    vise_gameui_api_v1 api{};
    if (!fetch_gameui_api(services, api))
        return;

    // Flush any pending phoneAppBadge updates on the script thread.
    constexpr uint32_t kDotEnd =
        static_cast<uint32_t>(offsetof(vise_gameui_api_v1, phone_app_dot) +
                              sizeof(api.phone_app_dot));
    if (api.size >= kDotEnd && api.phone_app_dot) {
        std::vector<std::pair<uint32_t, bool>> dirty_badges;
        {
            std::scoped_lock lock(rt.mutex);
            for (const auto& app : rt.phone_apps) {
                if (app.vise_id != 0u && app.badge_dirty)
                    dirty_badges.emplace_back(app.vise_id, app.badge);
            }
        }
        for (const auto& [vid, on] : dirty_badges) {
            if (api.phone_app_dot(api.ctx, vid, on ? 1 : 0) == VISE_OK) {
                std::scoped_lock lock(rt.mutex);
                for (auto& app : rt.phone_apps) {
                    if (app.vise_id == vid && app.badge == on) {
                        app.badge_dirty = false;
                        break;
                    }
                }
            }
        }
    }

    constexpr uint32_t kScreenStateEnd =
        static_cast<uint32_t>(offsetof(vise_gameui_api_v1, phone_screen_state) +
                              sizeof(api.phone_screen_state));
    if (api.size >= kScreenStateEnd && api.phone_screen_state) {
        vise_gameui_phone_state_v1 state{};
        state.size = sizeof(state);
        if (api.phone_screen_state(api.ctx, &state) != VISE_OK)
            return;

        bool any_advanced = false;
        {
            std::scoped_lock lock(rt.mutex);
            for (const auto& app : rt.phone_apps) {
                if (app.vise_id == 0u)
                    continue;
                if (state.home_fill_generation > app.last_fill_gen) {
                    any_advanced = true;
                    break;
                }
            }
        }
        if (!any_advanced)
            return;

        std::unique_ptr<vise_gameui_phone_home_v1> home;
        bool has_home = false;
        constexpr uint32_t kHomeAppsEnd =
            static_cast<uint32_t>(offsetof(vise_gameui_api_v1, phone_home_apps) +
                                  sizeof(api.phone_home_apps));
        if (api.size >= kHomeAppsEnd && api.phone_home_apps && state.home_active != 0u) {
            try {
                home = std::make_unique<vise_gameui_phone_home_v1>();
                if (api.phone_home_apps(api.ctx, home.get()) == VISE_OK)
                    has_home = true;
            } catch (...) {
            }
        }

        std::scoped_lock lock(rt.mutex);
        for (auto& app : rt.phone_apps) {
            if (app.vise_id == 0u)
                continue;
            if (state.home_fill_generation <= app.last_fill_gen)
                continue;
            const uint64_t delta = state.home_fill_generation - app.last_fill_gen;
            bool present = true;
            if (has_home && home) {
                present = false;
                const uint32_t count = std::min<uint32_t>(home->count, VISE_GAMEUI_PHONE_HOME_MAX);
                for (uint32_t i = 0; i < count; ++i) {
                    if (home->apps[i].id == app.vise_id) {
                        present = true;
                        break;
                    }
                }
            }
            if (present)
                app.shown += static_cast<int>(std::min<uint64_t>(delta, 1000000ull));
            app.last_fill_gen = state.home_fill_generation;
        }
        return;
    }

    constexpr uint32_t kIsOpenEnd =
        static_cast<uint32_t>(offsetof(vise_gameui_api_v1, phone_is_open) +
                              sizeof(api.phone_is_open));
    if (api.size >= kIsOpenEnd && api.phone_is_open) {
        int32_t is_open = 0;
        if (api.phone_is_open(api.ctx, &is_open) != VISE_OK)
            return;
        std::scoped_lock lock(rt.mutex);
        for (auto& app : rt.phone_apps) {
            if (app.vise_id == 0u)
                continue;
            if (is_open != 0) {
                if (!app.last_open) {
                    ++app.shown;
                    app.last_open = true;
                }
            } else {
                app.last_open = false;
            }
        }
    }
}

void VISE_CALL vh_native_post(void* post_ctx, uint64_t native_id, const uint64_t* args,
                              uint32_t argc, uint64_t ret);

bool service_has_native_tap(const vise_vh_compat_services_v1& services) noexcept
{
    constexpr uint32_t kTapEnd =
        static_cast<uint32_t>(offsetof(vise_vh_compat_services_v1, native_watch_tap) +
                              sizeof(services.native_watch_tap));
    return services.size >= kTapEnd && services.native_watch_tap != nullptr;
}

void unbind_native_watch(const vise_vh_compat_services_v1& services, uint64_t id) noexcept
{
    if (id == 0u)
        return;
    if (service_has_native_tap(services))
        (void)services.native_watch_tap(services.ctx, id, 0, nullptr, nullptr);
    else if (services.native_watch)
        (void)services.native_watch(services.ctx, id, 0);
}

int bind_native_watch(const vise_vh_compat_services_v1& services, uint64_t id) noexcept
{
    if (service_has_native_tap(services))
        return services.native_watch_tap(services.ctx, id, 1, &vh_native_post, nullptr);
    if (services.native_watch)
        return services.native_watch(services.ctx, id, 1);
    return 0;
}

bool invoke_native_watcher_seh(NativeWatcher fn, uint64_t id, const uint64_t* args,
                               int argc, const uint64_t* ret) noexcept
{
#ifdef VISE_VH_PENGVIN
    return vise::compat::vh_platform::guarded_call([&]() { fn(id, args, argc, ret); });
#endif
#ifdef _MSC_VER
    __try {
#endif
        fn(id, args, argc, ret);
        return true;
#ifdef _MSC_VER
    } __except (EXCEPTION_EXECUTE_HANDLER) {
        return false;
    }
#endif
}

void drop_native_watchers(ViceHookRuntime& rt, uint64_t id,
                          const NativeWatcher* bad, size_t bad_count) noexcept
{
    bool unhook = false;
    vise_vh_compat_services_v1 services{};
    {
        std::scoped_lock lock(rt.mutex);
        services = rt.services;
        for (auto it = rt.native_watchers.begin(); it != rt.native_watchers.end(); ++it) {
            if (it->id != id)
                continue;
            size_t kept = 0u;
            for (size_t i = 0u; i < it->count; ++i) {
                bool drop = false;
                for (size_t b = 0u; b < bad_count; ++b) {
                    if (it->slots[i].fn == bad[b]) {
                        drop = true;
                        break;
                    }
                }
                if (!drop)
                    it->slots[kept++] = it->slots[i];
            }
            for (size_t i = kept; i < it->count; ++i)
                it->slots[i] = {};
            it->count = kept;
            if (it->count == 0u) {
                unhook = true;
                rt.native_watchers.erase(it);
            }
            break;
        }
    }
    if (unhook)
        unbind_native_watch(services, id);
}

void log_native_watch_refused(ViceHookRuntime& rt) noexcept
{
    bool log_now = false;
    {
        std::scoped_lock lock(rt.mutex);
        if (!rt.logged_native_watch_refused) {
            rt.logged_native_watch_refused = true;
            log_now = true;
        }
    }
    if (log_now) {
        log_to_host(VISE_LOG_WARN,
                    "[ViceHook] nativeWatch refused: host cannot deliver game-script post-calls");
    }
}

void forget_native_watcher(ViceHookRuntime& rt, uint64_t id, NativeWatcher watcher) noexcept
{
    std::scoped_lock lock(rt.mutex);
    std::erase_if(rt.native_watchers, [id, watcher](NativeWatchEntry& entry) {
        if (entry.id != id)
            return false;
        size_t kept = 0u;
        for (size_t i = 0u; i < entry.count; ++i) {
            if (entry.slots[i].fn != watcher)
                entry.slots[kept++] = entry.slots[i];
        }
        for (size_t i = kept; i < entry.count; ++i)
            entry.slots[i] = {};
        entry.count = kept;
        return entry.count == 0u;
    });
}

void unbind_owned_native_watches(ViceHookRuntime& rt, HMODULE module, bool all_modules) noexcept
{
    std::vector<uint64_t> ids;
    vise_vh_compat_services_v1 services{};
    {
        std::scoped_lock lock(rt.mutex);
        services = rt.services;
        for (const auto& entry : rt.native_watchers) {
            if (entry.id == 0u || entry.count == 0u)
                continue;
            bool drop = false;
            bool keep = false;
            for (size_t i = 0u; i < entry.count; ++i) {
                const auto& slot = entry.slots[i];
                const bool owned = all_modules || slot.owner == module ||
                                   (module && module_from_address(reinterpret_cast<const void*>(slot.fn)) == module);
                if (owned)
                    drop = true;
                else
                    keep = true;
            }
            if (drop && !keep) {
                try {
                    ids.push_back(entry.id);
                } catch (...) {
                }
            }
        }
    }
    for (const uint64_t id : ids)
        unbind_native_watch(services, id);
}

void wait_watch_calls_idle() noexcept
{
    for (int i = 0; i < 2000; ++i) {
        if (watch_calls_in_flight.load(std::memory_order_acquire) == 0u)
            return;
        Sleep(1);
    }
}

void VISE_CALL vh_native_post(void* /*post_ctx*/, uint64_t native_id, const uint64_t* args,
                              uint32_t argc, uint64_t ret)
{
    struct InFlight {
        InFlight() noexcept { watch_calls_in_flight.fetch_add(1u, std::memory_order_acq_rel); }
        ~InFlight() noexcept { watch_calls_in_flight.fetch_sub(1u, std::memory_order_acq_rel); }
    } in_flight;

    if (native_id == 0u || (argc > 0u && !args))
        return;

    auto& rt = runtime();
    std::array<NativeWatcher, kMaxWatchersPerNative> fns{};
    size_t count = 0u;
    {
        std::scoped_lock lock(rt.mutex);
        for (const auto& entry : rt.native_watchers) {
            if (entry.id != native_id)
                continue;
            count = std::min(entry.count, fns.size());
            for (size_t i = 0u; i < count; ++i)
                fns[i] = entry.slots[i].fn;
            break;
        }
    }
    if (count == 0u)
        return;

    uint64_t ret_cell = ret;
    const uint64_t* ret_ptr = &ret_cell;
    std::array<NativeWatcher, kMaxWatchersPerNative> faulted{};
    size_t fault_count = 0u;
    {
        struct Guard {
            bool previous;
            Guard() noexcept : previous(g_in_native_watcher) { g_in_native_watcher = true; }
            ~Guard() noexcept { g_in_native_watcher = previous; }
        } guard;
        for (size_t i = 0u; i < count; ++i) {
            if (!fns[i])
                continue;
            bool ok = false;
            try {
                ok = invoke_native_watcher_seh(fns[i], native_id, args, static_cast<int>(argc), ret_ptr);
            } catch (...) {
                ok = false;
            }
            if (!ok && fault_count < faulted.size()) {
                faulted[fault_count++] = fns[i];
                log_to_host(VISE_LOG_ERROR, "[ViceHook] native watcher faulted and was dropped");
            }
        }
    }
    if (fault_count != 0u)
        drop_native_watchers(rt, native_id, faulted.data(), fault_count);
}

void cleanup_module_resources(ViceHookRuntime& rt, HMODULE module, bool all_modules, bool watches_already_unbound) noexcept
{
    vise::compat::drop_scenes(all_modules ? nullptr : module);
    gravity_drop(module, all_modules);
    std::vector<int> marker_ids;
    std::vector<uint32_t> phone_vise_ids;
    std::vector<uint64_t> unwatched_natives;
    vise_vh_compat_services_v1 services{};
    {
        std::scoped_lock lock(rt.mutex);
        services = rt.services;

        for (auto it = rt.map_markers.begin(); it != rt.map_markers.end();) {
            if (all_modules || it->owner == module) {
                try {
                    marker_ids.push_back(it->id);
                } catch (...) {
                }
                it = rt.map_markers.erase(it);
            } else {
                ++it;
            }
        }

        for (auto it = rt.phone_apps.begin(); it != rt.phone_apps.end();) {
            if (all_modules || it->owner == module) {
                try {
                    phone_vise_ids.push_back(it->vise_id);
                } catch (...) {
                }
                it = rt.phone_apps.erase(it);
            } else {
                ++it;
            }
        }

        for (auto it = rt.native_watchers.begin(); it != rt.native_watchers.end();) {
            size_t kept = 0u;
            for (size_t i = 0u; i < it->count; ++i) {
                const auto& slot = it->slots[i];
                const bool owned = all_modules || slot.owner == module ||
                                   (module && module_from_address(reinterpret_cast<const void*>(slot.fn)) == module);
                if (!owned)
                    it->slots[kept++] = slot;
            }
            for (size_t i = kept; i < it->count; ++i)
                it->slots[i] = {};
            it->count = kept;
            if (it->count == 0u) {
                try {
                    unwatched_natives.push_back(it->id);
                } catch (...) {
                }
                it = rt.native_watchers.erase(it);
            } else {
                ++it;
            }
        }
    }

    for (const int blip_id : marker_ids) {
        if (blip_id == 0)
            continue;
        uint64_t cell = static_cast<uint32_t>(blip_id);
        vise_native_ctx_v1 remove_call{};
        const vise_status_t st = invoke_game_status(
            vise::natives::MAP::REMOVE_BLIP, {reinterpret_cast<uint64_t>(&cell)}, remove_call);
        if (st != VISE_OK && !all_modules) {
            std::scoped_lock lock(rt.mutex);
            try {
                rt.pending_blip_removals.push_back(blip_id);
            } catch (...) {
            }
        }
    }

    if (!phone_vise_ids.empty()) {
        vise_gameui_api_v1 api{};
        if (fetch_gameui_api(services, api)) {
            for (const uint32_t vise_id : phone_vise_ids) {
                if (vise_id == 0u)
                    continue;
                const vise_status_t st = api.phone_app_remove(api.ctx, vise_id);
                if (st == VISE_ERR_UNAVAILABLE && !all_modules) {
                    std::scoped_lock lock(rt.mutex);
                    try {
                        rt.pending_phone_removals.push_back(vise_id);
                    } catch (...) {
                    }
                }
            }
        }
    }

    if (!watches_already_unbound) {
        for (const uint64_t native_id : unwatched_natives)
            unbind_native_watch(services, native_id);
    }
}

} // namespace

// --- ViceHook v0.10.0 / v0.10.1 Public C ABI Exports ---

VH_API int keyToText(DWORD vk, char* out, int cap)
{
    if (vk == 0u || vk >= 256u ||
        (vk >= VK_GAMEPAD_A && vk <= VK_GAMEPAD_RIGHT_THUMBSTICK_LEFT)) {
        return copy_utf8({}, out, cap);
    }

#ifdef VISE_VH_PENGVIN
    // ToUnicodeEx in the player's layout with the held modifiers: the host's keyboard.key_text.
    char typed[64]{};
    const std::size_t typed_len = vise::compat::vh_platform::key_text(vk, typed, sizeof(typed));
    if (typed_len == 0u || typed_len > sizeof(typed))
        return copy_utf8({}, out, cap);
    for (std::size_t i = 0; i < typed_len; ++i) {
        const auto byte = static_cast<unsigned char>(typed[i]);
        if (byte < 0x20u || byte == 0x7Fu)
            return copy_utf8({}, out, cap);
    }
    return copy_utf8(std::string_view(typed, typed_len), out, cap);
#else
    BYTE state[256]{};
    const auto capture = [&state](int key, int combined) noexcept {
        if ((GetAsyncKeyState(key) & 0x8000) != 0) {
            state[key] = 0x80u;
            state[combined] = 0x80u;
        }
    };
    capture(VK_LSHIFT, VK_SHIFT);
    capture(VK_RSHIFT, VK_SHIFT);
    capture(VK_SHIFT, VK_SHIFT);
    capture(VK_LCONTROL, VK_CONTROL);
    capture(VK_RCONTROL, VK_CONTROL);
    capture(VK_CONTROL, VK_CONTROL);
    capture(VK_LMENU, VK_MENU);
    capture(VK_RMENU, VK_MENU);
    capture(VK_MENU, VK_MENU);

    const HKL layout = GetKeyboardLayout(0);
    const UINT scan = MapVirtualKeyExW(vk, MAPVK_VK_TO_VSC, layout);
    wchar_t wbuf[16]{};
    constexpr UINT kToUnicodeNoStateChange = 0x4u;
    const int rc = ToUnicodeEx(vk, scan, state, wbuf, static_cast<int>(std::size(wbuf)),
                               kToUnicodeNoStateChange, layout);
    if (rc <= 0)
        return copy_utf8({}, out, cap);

    for (int i = 0; i < rc; ++i) {
        if (wbuf[i] < 0x20 || wbuf[i] == 0x7F)
            return copy_utf8({}, out, cap);
    }

    char utf8[64]{};
    const int utf8_len = WideCharToMultiByte(CP_UTF8, 0, wbuf, rc, utf8,
                                             static_cast<int>(sizeof(utf8)), nullptr, nullptr);
    if (utf8_len <= 0)
        return copy_utf8({}, out, cap);

    return copy_utf8(std::string_view(utf8, static_cast<size_t>(utf8_len)), out, cap);
#endif
}

VH_API float getTextWidth(const char* utf8, float size)
{
    if (!utf8 || utf8[0] == '\0' || !std::isfinite(size) || size <= 0.0f || size > 1.0e6f)
        return 0.0f;

    auto& rt = runtime();
    float vw = rt.viewport_w.load(std::memory_order_acquire);
    float vh = rt.viewport_h.load(std::memory_order_acquire);
    if ((vw < 1.0f || vh < 1.0f) && is_live_game_session()) {
        if (query_live_window_client_size(vw, vh)) {
            rt.viewport_w.store(vw, std::memory_order_release);
            rt.viewport_h.store(vh, std::memory_order_release);
        }
    }
    if (vw < 1.0f || vh < 1.0f)
        return 0.0f;
    return vise::compat::ViceHookRaster::measure_text_width(utf8, size, vw, vh, 0);
}

namespace {

bool vh_font_file_name(const char* utf8) noexcept
{
    if (std::strchr(utf8, '\\') != nullptr || std::strchr(utf8, '/') != nullptr)
        return true;
    const std::size_t n = std::strlen(utf8);
    if (n < 4)
        return false;
    char ext[5]{};
    for (int i = 0; i < 4; ++i) {
        char c = utf8[n - 4u + static_cast<std::size_t>(i)];
        if (c >= 'A' && c <= 'Z')
            c = static_cast<char>(c - 'A' + 'a');
        ext[i] = c;
    }
    return std::strcmp(ext, ".ttf") == 0 || std::strcmp(ext, ".otf") == 0 || std::strcmp(ext, ".ttc") == 0;
}

std::filesystem::path vh_utf8_path(std::string_view text)
{
    const auto* begin = reinterpret_cast<const char8_t*>(text.data());
    return std::filesystem::path(std::u8string_view(begin, text.size()));
}

} // namespace

VH_API int createFont(const char* utf8PathOrFamily, int weight, BOOL italic)
{
    if (!utf8PathOrFamily || utf8PathOrFamily[0] == '\0' || weight < 0 || weight > 999)
        return -1;
    try {
        const bool italic_face = italic != FALSE;
        if (vh_font_file_name(utf8PathOrFamily)) {
            std::filesystem::path path = vh_utf8_path(utf8PathOrFamily);
            if (path.is_relative()) {
                const auto& base = runtime().self_dir;
                if (base.empty())
                    return -1;
                path = base / path;
            }
            std::error_code ec;
            const std::filesystem::path canon = std::filesystem::weakly_canonical(path, ec);
            const std::filesystem::path resolved = ec ? path : canon;
            ec.clear();
            if (!std::filesystem::is_regular_file(resolved, ec) || ec)
                return -1;
            return vise::compat::vicehook_create_font(resolved.wstring().c_str(), nullptr, weight, italic_face);
        }
        const int family_weight = weight == 0 ? 400 : weight;
        return vise::compat::vicehook_create_font(nullptr, utf8PathOrFamily, family_weight, italic_face);
    } catch (...) {
        return -1;
    }
}

VH_API float getTextWidthFont(const char* utf8, float size, int font)
{
    if (!utf8 || utf8[0] == '\0' || !std::isfinite(size) || size <= 0.0f || size > 1.0e6f)
        return 0.0f;

    auto& rt = runtime();
    float vw = rt.viewport_w.load(std::memory_order_acquire);
    float vh = rt.viewport_h.load(std::memory_order_acquire);
    if ((vw < 1.0f || vh < 1.0f) && is_live_game_session()) {
        if (query_live_window_client_size(vw, vh)) {
            rt.viewport_w.store(vw, std::memory_order_release);
            rt.viewport_h.store(vh, std::memory_order_release);
        }
    }
    if (vw < 1.0f || vh < 1.0f)
        return 0.0f;
    return vise::compat::ViceHookRaster::measure_text_width(utf8, size, vw, vh, font);
}

VH_API BOOL getImageInfo(int texture, int* width, int* height, int* frames, int* durationMs)
{
    if (texture <= 0)
        return FALSE;
    try {
        auto& overlay = runtime().overlay;
        const auto id = static_cast<uint32_t>(texture);
        if (!overlay.has_texture(id))
            return FALSE;
        int w = 0;
        int h = 0;
        int frame_count = 1;
        int duration = 0;
        if (overlay.texture_is_memory(id)) {
            uint32_t mw = 0;
            uint32_t mh = 0;
            if (!overlay.memory_texture_size(id, mw, mh))
                return FALSE;
            w = static_cast<int>(mw);
            h = static_cast<int>(mh);
        } else {
            const std::string path = overlay.texture_path(id);
            if (path.empty() || !vise::compat::vicehook_image_info(path, w, h, frame_count, duration))
                return FALSE;
        }
        if (width)
            *width = w;
        if (height)
            *height = h;
        if (frames)
            *frames = frame_count;
        if (durationMs)
            *durationMs = duration;
        return TRUE;
    } catch (...) {
        return FALSE;
    }
}

VH_API void unloadHandlerRegister(HMODULE module, void (*handler)(void))
{
    if (!module || !handler)
        return;
    auto& rt = runtime();
    std::scoped_lock lock(rt.mutex);
    for (const auto& existing : rt.unload_handlers) {
        if (existing.module == module && existing.handler == handler)
            return;
    }
    try {
        rt.unload_handlers.push_back(UnloadHandlerRecord{module, handler});
    } catch (...) {
    }
}

VH_API BOOL nativeWatch(uint64_t id, NativeWatcher watcher)
{
    if (id == 0u || id == vise::natives::PLAYER::PLAYER_PED_ID || !watcher)
        return FALSE;

    auto& rt = runtime();
    HMODULE owner = nullptr;
    vise_vh_compat_services_v1 services{};
    {
        std::scoped_lock lock(rt.mutex);
        if (!on_script_context(rt))
            return FALSE;
        owner = current_script_module(rt, _ReturnAddress());
        if (!owner)
            owner = module_from_address(reinterpret_cast<const void*>(watcher));
        services = rt.services;
    }
    if (!nativeExists(id))
        return FALSE;

    const bool host_can_hook = service_has_native_tap(services) || services.native_watch != nullptr;
    bool need_hook = false;
    bool refused = false;
    {
        std::scoped_lock lock(rt.mutex);
        NativeWatchEntry* entry = nullptr;
        for (auto& item : rt.native_watchers) {
            if (item.id == id) {
                entry = &item;
                break;
            }
        }
        if (entry) {
            for (size_t i = 0u; i < entry->count; ++i) {
                if (entry->slots[i].fn == watcher)
                    return TRUE;
            }
            if (entry->count >= kMaxWatchersPerNative)
                return FALSE;
            if (!host_can_hook) {
                refused = true;
            } else {
                entry->slots[entry->count++] = NativeWatchSlot{watcher, owner};
            }
        } else if (!host_can_hook) {
            refused = true;
        } else {
            try {
                NativeWatchEntry created{};
                created.id = id;
                created.slots[0] = NativeWatchSlot{watcher, owner};
                created.count = 1u;
                rt.native_watchers.push_back(created);
                need_hook = true;
            } catch (...) {
                return FALSE;
            }
        }
    }

    if (refused) {
        log_native_watch_refused(rt);
        return FALSE;
    }
    if (need_hook && !bind_native_watch(services, id)) {
        forget_native_watcher(rt, id, watcher);
        log_native_watch_refused(rt);
        return FALSE;
    }
    return TRUE;
}

VH_API BOOL phoneAppAdd(uint32_t id, uint64_t icon)
{
    if (id == 0u)
        return FALSE;

    auto& rt = runtime();
    vise_vh_compat_services_v1 services{};
    HMODULE owner = nullptr;
    bool already_added = false;
    {
        std::scoped_lock lock(rt.mutex);
        if (!on_script_context(rt))
            return FALSE;
        services = rt.services;
        owner = current_script_module(rt, _ReturnAddress());
        for (const auto& app : rt.phone_apps) {
            if (app.vh_id == id) {
                already_added = true;
                break;
            }
        }
        if (!already_added && rt.phone_apps.size() >= kMaxPhoneApps)
            return FALSE;
    }

    bool reserved = false;
    if (!already_added) {
        std::scoped_lock lock(rt.mutex);
        if (!on_script_context(rt))
            return FALSE;
        if (rt.phone_apps.size() >= kMaxPhoneApps)
            return FALSE;
        for (const auto& app : rt.phone_apps) {
            if (app.vh_id == id) {
                already_added = true;
                break;
            }
        }
        if (!already_added) {
            try {
                rt.phone_apps.push_back(PhoneAppRecord{id, 0u, icon, 0, 0u, false, owner});
                reserved = true;
            } catch (...) {
                return FALSE;
            }
        }
    }

    auto rollback_reservation = [&]() {
        if (!reserved)
            return;
        std::scoped_lock lock(rt.mutex);
        std::erase_if(rt.phone_apps, [id](const PhoneAppRecord& app) {
            return app.vh_id == id && app.vise_id == 0u;
        });
    };

    vise_gameui_api_v1 api{};
    if (!fetch_gameui_api(services, api)) {
        rollback_reservation();
        return FALSE;
    }

    char name[32]{};
    std::snprintf(name, sizeof(name), "vh_app_%08X", static_cast<unsigned>(id));
    uint32_t vise_id = 0u;
    const vise_status_t status = api.phone_app_add(api.ctx, name, name, icon, &vise_id);
    if ((status != VISE_OK && status != VISE_ERR_UNAVAILABLE) || vise_id == 0u) {
        rollback_reservation();
        return FALSE;
    }

    uint64_t fill_gen = 0u;
    bool open_now = false;
    int initial_shown = 0;
    constexpr uint32_t kScreenStateEnd =
        static_cast<uint32_t>(offsetof(vise_gameui_api_v1, phone_screen_state) +
                              sizeof(api.phone_screen_state));
    if (api.size >= kScreenStateEnd && api.phone_screen_state) {
        vise_gameui_phone_state_v1 state{};
        state.size = sizeof(state);
        if (api.phone_screen_state(api.ctx, &state) == VISE_OK) {
            fill_gen = state.home_fill_generation;
            open_now = (state.home_active != 0u);
        }
    } else {
        constexpr uint32_t kIsOpenEnd =
            static_cast<uint32_t>(offsetof(vise_gameui_api_v1, phone_is_open) +
                                  sizeof(api.phone_is_open));
        if (api.size >= kIsOpenEnd && api.phone_is_open) {
            int32_t is_open = 0;
            if (api.phone_is_open(api.ctx, &is_open) == VISE_OK)
                open_now = (is_open != 0);
        }
    }

    if (!already_added && status == VISE_OK && open_now) {
        constexpr uint32_t kHomeAppsEnd =
            static_cast<uint32_t>(offsetof(vise_gameui_api_v1, phone_home_apps) +
                                  sizeof(api.phone_home_apps));
        if (api.size >= kHomeAppsEnd && api.phone_home_apps) {
            try {
                auto home = std::make_unique<vise_gameui_phone_home_v1>();
                if (api.phone_home_apps(api.ctx, home.get()) == VISE_OK) {
                    const uint32_t count = std::min<uint32_t>(home->count, VISE_GAMEUI_PHONE_HOME_MAX);
                    for (uint32_t i = 0; i < count; ++i) {
                        if (home->apps[i].id == vise_id) {
                            initial_shown = 1;
                            break;
                        }
                    }
                }
            } catch (...) {
            }
        }
    }

    bool committed = false;
    {
        std::scoped_lock lock(rt.mutex);
        for (auto& app : rt.phone_apps) {
            if (app.vh_id != id)
                continue;
            if (reserved && app.vise_id != 0u)
                continue;
            app.vise_id = vise_id;
            app.icon = icon;
            if (reserved) {
                app.shown = initial_shown;
                app.last_fill_gen = fill_gen;
                app.last_open = open_now;
                if (!app.owner)
                    app.owner = owner;
            }
            committed = true;
            break;
        }
        if (!committed && !reserved && rt.phone_apps.size() < kMaxPhoneApps) {
            try {
                rt.phone_apps.push_back(
                    PhoneAppRecord{id, vise_id, icon, initial_shown, fill_gen, open_now, owner});
                committed = true;
            } catch (...) {
                committed = false;
            }
        }
    }
    if (!committed) {
        (void)api.phone_app_remove(api.ctx, vise_id);
        rollback_reservation();
        return FALSE;
    }
    return TRUE;
}

VH_API BOOL phoneAppRemove(uint32_t id)
{
    if (id == 0u)
        return FALSE;

    auto& rt = runtime();
    vise_vh_compat_services_v1 services{};
    uint32_t vise_id = 0u;
    {
        std::scoped_lock lock(rt.mutex);
        if (!on_script_context(rt))
            return FALSE;
        services = rt.services;
        bool found = false;
        for (const auto& app : rt.phone_apps) {
            if (app.vh_id == id) {
                vise_id = app.vise_id;
                found = true;
                break;
            }
        }
        if (!found)
            return FALSE;
    }

    bool queue = false;
    if (vise_id != 0u) {
        vise_gameui_api_v1 api{};
        if (!fetch_gameui_api(services, api))
            return FALSE;
        const vise_status_t st = api.phone_app_remove(api.ctx, vise_id);
        if (st == VISE_ERR_UNAVAILABLE) {
            queue = true;
        } else if (st != VISE_OK && st != VISE_ERR_NOT_FOUND) {
            return FALSE;
        }
    }

    std::scoped_lock lock(rt.mutex);
    for (auto it = rt.phone_apps.begin(); it != rt.phone_apps.end(); ++it) {
        if (it->vh_id == id) {
            rt.phone_apps.erase(it);
            break;
        }
    }
    if (queue) {
        try {
            rt.pending_phone_removals.push_back(vise_id);
        } catch (...) {
        }
    }
    return TRUE;
}

VH_API int phoneAppShown(uint32_t id)
{
    if (id == 0u)
        return -1;
    auto& rt = runtime();
    {
        std::scoped_lock lock(rt.mutex);
        if (!on_script_context(rt))
            return -1;
    }
    refresh_phone_apps_shown(rt);
    std::scoped_lock lock(rt.mutex);
    for (const auto& app : rt.phone_apps) {
        if (app.vh_id == id)
            return app.shown;
    }
    return -1;
}

VH_API int mapMarkerAdd(Vector3 pos, uint32_t style)
{
    if (!finite_vec3(pos))
        return 0;

    auto& rt = runtime();
    HMODULE owner = nullptr;
    {
        std::scoped_lock lock(rt.mutex);
        if (!on_script_context(rt))
            return 0;
        owner = current_script_module(rt, _ReturnAddress());
    }

    const uint32_t effective_style = (style != 0u) ? style : VH_MARKER_WAYPOINT;
    vise_native_ctx_v1 call{};
    if (!invoke_game_ctx(vise::natives::MAP::BLIP_ADD_FOR_COORDS,
                         {static_cast<uint64_t>(effective_style), pack_vec3_xy(pos), pack_vec3_z(pos)},
                         call) ||
        call.return_count < 1u) {
        return 0;
    }
    const int blip_id = static_cast<int>(static_cast<int32_t>(static_cast<uint32_t>(call.returns[0])));
    if (blip_id == 0)
        return 0;

    forget_marker_colour(blip_id);
    bool stored = false;
    {
        std::scoped_lock lock(rt.mutex);
        for (auto& existing : rt.map_markers) {
            if (existing.id == blip_id) {
                existing.following = false;
                existing.entity = {};
                existing.owner = owner;
                return blip_id;
            }
        }
        try {
            rt.map_markers.push_back(MapMarkerRecord{blip_id, false, Entity{}, owner});
            stored = true;
        } catch (...) {
        }
    }
    if (!stored) {
        uint64_t cell = static_cast<uint32_t>(blip_id);
        vise_native_ctx_v1 remove_call{};
        (void)invoke_game_status(vise::natives::MAP::REMOVE_BLIP,
                                 {reinterpret_cast<uint64_t>(&cell)}, remove_call);
        return 0;
    }
    return blip_id;
}

VH_API int mapMarkerAddForEntity(Entity entity, uint32_t style)
{
    if (!entity.valid())
        return 0;

    auto& rt = runtime();
    HMODULE owner = nullptr;
    {
        std::scoped_lock lock(rt.mutex);
        if (!on_script_context(rt))
            return 0;
        owner = current_script_module(rt, _ReturnAddress());
    }

    vise_native_ctx_v1 exists_call{};
    if (!invoke_game_ctx(vise::natives::ENTITY::DOES_ENTITY_EXIST, {entity.a, entity.b}, exists_call) ||
        exists_call.return_count < 1u || exists_call.returns[0] == 0u) {
        return 0;
    }
    vise_native_ctx_v1 pos_call{};
    if (!invoke_game_ctx(vise::natives::ENTITY::GET_ENTITY_COORDS, {entity.a, entity.b, 0ull}, pos_call) ||
        pos_call.return_count < 2u) {
        return 0;
    }
    const Vector3 pos = unpack_vec3(pos_call.returns[0], pos_call.returns[1]);
    if (!finite_vec3(pos))
        return 0;

    const uint32_t effective_style = (style != 0u) ? style : VH_MARKER_WAYPOINT;
    vise_native_ctx_v1 add_call{};
    if (!invoke_game_ctx(vise::natives::MAP::BLIP_ADD_FOR_COORDS,
                         {static_cast<uint64_t>(effective_style), pack_vec3_xy(pos), pack_vec3_z(pos)},
                         add_call) ||
        add_call.return_count < 1u) {
        return 0;
    }
    const int blip_id = static_cast<int>(static_cast<int32_t>(static_cast<uint32_t>(add_call.returns[0])));
    if (blip_id == 0)
        return 0;

    forget_marker_colour(blip_id);
    bool stored = false;
    {
        std::scoped_lock lock(rt.mutex);
        for (auto& existing : rt.map_markers) {
            if (existing.id == blip_id) {
                existing.following = true;
                existing.entity = entity;
                existing.owner = owner;
                return blip_id;
            }
        }
        try {
            rt.map_markers.push_back(MapMarkerRecord{blip_id, true, entity, owner});
            stored = true;
        } catch (...) {
        }
    }
    if (!stored) {
        uint64_t cell = static_cast<uint32_t>(blip_id);
        vise_native_ctx_v1 remove_call{};
        (void)invoke_game_status(vise::natives::MAP::REMOVE_BLIP,
                                 {reinterpret_cast<uint64_t>(&cell)}, remove_call);
        return 0;
    }
    return blip_id;
}

VH_API BOOL mapMarkerMove(int id, Vector3 pos)
{
    if (id == 0 || !finite_vec3(pos))
        return FALSE;

    auto& rt = runtime();
    {
        std::scoped_lock lock(rt.mutex);
        if (!on_script_context(rt))
            return FALSE;
        const bool found = std::ranges::any_of(rt.map_markers, [id](const MapMarkerRecord& marker) {
            return marker.id == id;
        });
        if (!found)
            return FALSE;
    }

    vise_native_ctx_v1 move_call{};
    if (!invoke_game_ctx(vise::natives::MAP::SET_BLIP_COORDS,
                         {static_cast<uint64_t>(static_cast<uint32_t>(id)),
                          pack_vec3_xy(pos), pack_vec3_z(pos)},
                         move_call) ||
        (move_call.return_count != 0u && move_call.returns[0] == 0u)) {
        return FALSE;
    }

    std::scoped_lock lock(rt.mutex);
    for (auto& marker : rt.map_markers) {
        if (marker.id == id) {
            marker.following = false;
            marker.entity = {};
            break;
        }
    }
    return TRUE;
}

VH_API BOOL mapMarkerRemove(int id)
{
    if (id == 0)
        return FALSE;

    auto& rt = runtime();
    {
        std::scoped_lock lock(rt.mutex);
        if (!on_script_context(rt))
            return FALSE;
        const bool found = std::ranges::any_of(rt.map_markers, [id](const MapMarkerRecord& marker) {
            return marker.id == id;
        });
        if (!found)
            return FALSE;
    }

    uint64_t cell = static_cast<uint32_t>(id);
    vise_native_ctx_v1 remove_call{};
    const vise_status_t st = invoke_game_status(
        vise::natives::MAP::REMOVE_BLIP, {reinterpret_cast<uint64_t>(&cell)}, remove_call);
    const bool defer = st == VISE_ERR_UNAVAILABLE || (g_in_unload_handler && st != VISE_OK);
    if (st != VISE_OK && !defer)
        return FALSE;

    {
        std::scoped_lock lock(rt.mutex);
        std::erase_if(rt.map_markers, [id](const MapMarkerRecord& marker) { return marker.id == id; });
        if (defer) {
            try {
                rt.pending_blip_removals.push_back(id);
            } catch (...) {
            }
        }
    }
    forget_marker_colour(id);
    return TRUE;
}

VH_API BOOL mapMarkerName(int id, uint32_t label)
{
    if (id == 0)
        return FALSE;

    auto& rt = runtime();
    {
        std::scoped_lock lock(rt.mutex);
        if (!on_script_context(rt))
            return FALSE;
        const bool found = std::ranges::any_of(rt.map_markers, [id](const MapMarkerRecord& m) {
            return m.id == id;
        });
        if (!found)
            return FALSE;
    }

    vise_native_ctx_v1 name_call{};
    return invoke_game_ctx(vise::natives::MAP::_BLIP_SET_TEXT_BY_HASH,
                           {static_cast<uint64_t>(static_cast<uint32_t>(id)),
                            static_cast<uint64_t>(label)},
                           name_call)
               ? TRUE
               : FALSE;
}

VH_API BOOL getFlowState(VhFlow* out)
{
    if (out)
        *out = VhFlow{FALSE, FALSE, FALSE, 0};
    if (!out)
        return FALSE;

    auto& rt = runtime();
    vise_vh_compat_services_v1 services{};
    {
        std::scoped_lock lock(rt.mutex);
        if (!on_script_context(rt))
            return FALSE;
        services = rt.services;
    }
    if (!gameStoryKnown())
        return FALSE;

    vise_native_ctx_v1 running_call{};
    if (!invoke_game_ctx(vise::story::flow_is_running_hash, {}, running_call) ||
        running_call.return_count < 1u) {
        return FALSE;
    }
    vise_native_ctx_v1 count_call{};
    if (!invoke_game_ctx(vise::story::flow_active_count_hash, {}, count_call) ||
        count_call.return_count < 1u) {
        return FALSE;
    }

    bool busy = false;
    vise_native_ctx_v1 status_call{};
    if (invoke_game_ctx(vise::story::flow_status_hash, {}, status_call) &&
        status_call.return_count >= 2u) {
        const auto flow_status =
            static_cast<vise::story::FlowStatus>(static_cast<int32_t>(status_call.returns[1]));
        busy = (flow_status == vise::story::FlowStatus::queued ||
                flow_status == vise::story::FlowStatus::running);
    }

    bool mission_active = false;
    vise_native_ctx_v1 mission_call{};
    if (invoke_game_ctx(vise::story::mission_active_hash, {}, mission_call) &&
        mission_call.return_count >= 1u) {
        mission_active = (mission_call.returns[0] != 0u);
    } else if (services.mission_flag) {
        mission_active = (services.mission_flag(services.ctx) > 0);
    }

    const bool running = (running_call.returns[0] != 0u);
    out->running = running ? TRUE : FALSE;
    out->ticking = (running && !mission_active) ? TRUE : FALSE;
    out->busy = busy ? TRUE : FALSE;
    out->activeNodes = static_cast<int>(static_cast<uint32_t>(count_call.returns[0]));
    return TRUE;
}

VH_API BOOL setFlowRunning(BOOL run)
{
    VhFlow state{};
    if (!getFlowState(&state))
        return FALSE;
    if (state.busy)
        return FALSE;

    const bool want = (run != FALSE);
    const bool is_running = (state.running != FALSE);
    auto& rt = runtime();

    if (want == is_running) {
        if (want) {
            std::scoped_lock lock(rt.mutex);
            rt.flow_stopped_while_ticking = false;
        }
        return TRUE;
    }

    vise_vh_compat_services_v1 services{};
    {
        std::scoped_lock lock(rt.mutex);
        if (want && !state.ticking && !rt.flow_stopped_while_ticking)
            return FALSE;
        services = rt.services;
    }

    if (!services.set_flow_running) {
        bool log_now = false;
        {
            std::scoped_lock lock(rt.mutex);
            if (!rt.logged_flow_toggle_unsupported) {
                rt.logged_flow_toggle_unsupported = true;
                log_now = true;
            }
        }
        if (log_now)
            log_to_host(VISE_LOG_WARN, "[ViceHook] setFlowRunning toggle unavailable on this host");
        return FALSE;
    }

    if (!services.set_flow_running(services.ctx, want ? 1 : 0))
        return FALSE;

    VhFlow after{};
    if (!getFlowState(&after) || (after.running != FALSE) != want)
        return FALSE;

    std::scoped_lock lock(rt.mutex);
    rt.flow_stopped_while_ticking = !want && (state.ticking != FALSE);
    return TRUE;
}

VH_API int getFlowActiveNodes(uint32_t* out, int cap)
{
    if (cap < 0)
        return -1;

    auto& rt = runtime();
    {
        std::scoped_lock lock(rt.mutex);
        if (!on_script_context(rt))
            return -1;
    }
    if (!gameStoryKnown())
        return -1;

    vise_native_ctx_v1 count_call{};
    if (!invoke_game_ctx(vise::story::flow_active_count_hash, {}, count_call) ||
        count_call.return_count < 1u) {
        return -1;
    }
    const uint32_t total = static_cast<uint32_t>(count_call.returns[0]);
    if (!out || cap == 0)
        return static_cast<int>(total);

    const uint32_t limit = std::min<uint32_t>(total, static_cast<uint32_t>(cap));
    for (uint32_t i = 0u; i < limit; ++i) {
        vise_native_ctx_v1 node_call{};
        if (!invoke_game_ctx(vise::story::flow_active_node_hash, {i}, node_call) ||
            node_call.return_count < 1u) {
            return -1;
        }
        out[i] = static_cast<uint32_t>(node_call.returns[0]);
    }
    return static_cast<int>(total);
}

#include "vh_0170.inc"
#include "vh_wave3.inc"
#include "vh_0340.inc"
#include "vh_0340_parity.inc"
#include "vh_0380.inc"

#ifdef VISE_VH_PENGVIN
// PengVIn port: mouse_proc's work for one on_mouse report. A report carries the buttons held, so
// each left, right or middle change is one WM_*BUTTON* message; the report is eaten when one of
// them, or its wheel, would be.
bool vise::compat::vicehook_port_mouse(uint32_t held, int32_t wheel) noexcept
{
    if (!g_mouse_hook_live.load(std::memory_order_acquire))
        return false;
    held &= 7u;
    const uint32_t before = g_mouse_held_report.exchange(held, std::memory_order_relaxed);
    const uint32_t flags = runtime().input_block_flags.load(std::memory_order_acquire);
    bool eat = false;
    for (uint32_t bit = 1u; bit <= 4u; bit <<= 1u) {
        if (((before ^ held) & bit) == 0u)
            continue;
        const bool down = (held & bit) != 0u;
        uint32_t buttons = g_mouse_buttons.load(std::memory_order_relaxed);
        vise::compat::vh_mouse_set_button(buttons, bit, down);
        g_mouse_buttons.store(buttons, std::memory_order_relaxed);
        uint32_t saw = g_mouse_game_saw.load(std::memory_order_relaxed);
        if (vise::compat::vh_mouse_eat(flags, true, bit, down, saw)) {
            eat = true;
            continue;
        }
        vise::compat::vh_mouse_note_game_saw(saw, bit, down);
        g_mouse_game_saw.store(saw, std::memory_order_relaxed);
    }
    if (wheel != 0) {
        int32_t total = g_mouse_wheel.load(std::memory_order_relaxed);
        vise::compat::vh_mouse_add_wheel(total, wheel);
        g_mouse_wheel.store(total, std::memory_order_relaxed);
        if (vise::compat::vh_mouse_eat(flags, true, 0u, false, g_mouse_game_saw.load(std::memory_order_relaxed)))
            eat = true;
    }
    return eat;
}

// PengVIn port: what the runner's patched imports and the mouse hook hide on Windows.
uint32_t vise::compat::vicehook_port_title_blocks(bool (&keys)[256]) noexcept
{
    auto& rt = runtime();
    uint32_t out = rt.input_block_flags.load(std::memory_order_acquire) & (VH_BLOCK_PAD_NAV | VH_BLOCK_MOUSE);
    if (game_blanks_polled_keyboard())
        out |= VH_BLOCK_KEYBOARD;
    for (int vk = 0; vk < 256; ++vk)
        keys[vk] = (out & VH_BLOCK_KEYBOARD) == 0u && game_hides_polled_key(vk);
    return out;
}
#endif
