#pragma once

#include <vise.h>
#include <vise/entry_hook.hpp>
#include <vise/fault_guard.hpp>
#include <vise/fiber_scheduler.hpp>
#include <vise/log_history.hpp>
#include <vise/native_registry.hpp>
#include <vise/perf_budget.hpp>

#include <array>
#include <atomic>
#include <condition_variable>
#include <cstddef>
#include <cstdint>
#include <mutex>
#include <string>
#include <string_view>
#include <thread>
#include <vector>

namespace vise::offline {

// One host thread owns this core and its plugin sessions. The host keeps the
// core alive until all its sessions have been destroyed.
class Core {
public:
    static constexpr std::size_t tick_capacity = 64;
    static constexpr std::size_t ui_capacity = 64;
    static constexpr std::size_t event_capacity = 64;
    static constexpr std::size_t script_capacity = vise::core::FiberScheduler::max_fibers;
    static constexpr std::size_t hud_capacity = 64;
    static constexpr std::size_t key_capacity = 64;
    static constexpr std::size_t pause_capacity = 64;
    static constexpr std::size_t hook_capacity = 128;
    static constexpr std::size_t max_ui_tab_name = 64;
    static constexpr std::size_t max_pause_label = VISE_PAUSE_ENTRY_MAX_LABEL_BYTES;
    static constexpr std::size_t max_event_name = VISE_EVENT_MAX_NAME_BYTES;
    static constexpr std::size_t max_event_payload = VISE_EVENT_MAX_PAYLOAD_BYTES;
    static constexpr std::size_t max_queued_events = 256;
    static constexpr std::size_t max_event_emit_depth = 8;
    using LogSink = void (*)(void*, vise_log_level_t, vise_str_view_t) noexcept;
    using UiTabObserver = void (*)(void*, vise_str_view_t) noexcept;

    struct PauseMenuBackend {
        void* user = nullptr;
        vise_status_t (*add_row)(void* user, std::string_view label,
                                 uint32_t* out_row_id) noexcept = nullptr;
        vise_status_t (*remove_row)(void* user, uint32_t row_id) noexcept = nullptr;
        vise_status_t (*set_page_active)(void* user, uint32_t row_id, bool active,
                                         bool restore_focus) noexcept = nullptr;
        vise_status_t (*add_row_ex)(void* user, std::string_view label,
                                    uint32_t icon_kind, uint32_t icon_index,
                                    uint64_t icon_key, uint32_t* out_row_id) noexcept = nullptr;
        bool (*is_pause_open)(void* user) noexcept = nullptr;
        // Providing a renderer bundles default rows. Check readiness before taking input.
        bool (*plugins_ready)() noexcept = nullptr;
        // How many default entries may take a native row of their own before the
        // rest share VISE Plugins. 0 bundles all of them.
        std::size_t direct_rows = 0;
        bool (*is_native_settings_open)(void* user) noexcept = nullptr;
    };

    enum class StartFailure {
        none,
        missing_entry,
        already_started,
        host_busy,
        init_failed,
        plugin_rejected_host_abi,
        info_size_too_small,
        abi_major_mismatch,
        abi_minor_too_new,
        invalid_metadata_view,
        plugin_faulted,
    };

    struct StartDiagnostic {
        StartFailure failure = StartFailure::none;
        vise_status_t status = VISE_OK;
        uint32_t expected_info_size = static_cast<uint32_t>(sizeof(vise_plugin_info_v1));
        uint32_t reported_info_size = 0;
        uint16_t host_abi_major = VISE_ABI_MAJOR;
        uint16_t host_abi_minor = VISE_ABI_MINOR;
        uint16_t reported_abi_major = 0;
        uint16_t reported_abi_minor = 0;
        bool has_reported_abi = false;
        vise::core::FaultReport fault{};
    };

    struct PluginTickPerf {
        std::string name;
        uint64_t ticks = 0;
        double last_ms = 0.0;
        double avg_ms = 0.0;
        double max_ms = 0.0;
        double total_ms = 0.0;
    };

    explicit Core(LogSink sink = nullptr, void* log_context = nullptr,
                  bool enable_overlay = false) noexcept;
    Core(const Core&) = delete;
    Core& operator=(const Core&) = delete;

    bool overlay_enabled() const noexcept;
    void set_overlay_enabled(bool enabled) noexcept;
    std::size_t ui_count() const noexcept;
    std::size_t event_subscription_count() const noexcept;
    // Whether a plugin subscribes to exactly this event; "*" doesn't count.
    bool has_event_subscription(std::string_view name) const noexcept;
    std::size_t script_count() const noexcept;
    std::size_t hud_count() const noexcept;
    std::size_t key_count() const noexcept;
    std::size_t pause_entry_count() const noexcept;
    std::size_t hook_count() const noexcept;
    void log(vise_log_level_t level, std::string_view message) const noexcept;

    // Emit a host-originated event over the ABI 1.3 event bus. Safe from any thread;
    // delivers synchronously when called on the active script tick thread unless
    // VISE_EVENT_EMIT_DEFERRED is set, and otherwise queues for the next dispatch().
    vise_status_t emit_event(std::string_view name, std::string_view payload_json = {},
                             uint32_t flags = VISE_EVENT_EMIT_NONE) noexcept;

    // Optional native/interface registry exposed via ABI 1.1 ("natives" capability).
    // Caller must keep the registry alive until Core is destroyed or cleared with nullptr.
    void set_native_registry(const vise::core::NativeRegistry* registry) noexcept;
    const vise::core::NativeRegistry* native_registry() const noexcept;
    bool natives_enabled() const noexcept;

    // Host log history exposed via ABI 1.7 ("log_read" capability, host->read_log).
    // Plugins may call read_log from any thread while they run, so set the history
    // before loading plugins and keep it alive and unchanged until every plugin has
    // been shut down (Core destroyed). Replacing or clearing it while plugins run is
    // not supported: set_log_history ignores the call then and returns false.
    bool set_log_history(const vise::core::LogHistory* history) noexcept;
    const vise::core::LogHistory* log_history() const noexcept;

    // Menu/UI input capture state exposed via ABI 1.2 (host->is_menu_open).
    void set_menu_open(bool open) noexcept;
    bool menu_open() const noexcept;

    // Matched target game image identity exposed via ABI 1.2 (host->target_image).
    void set_target_image(uint64_t base_address, uint64_t image_size, uint32_t coff_timestamp,
                          std::string_view build) noexcept;
    void clear_target_image() noexcept;
    bool has_target_image() const noexcept;

    // Each dispatch uses the registration order at its start. Removals take
    // effect immediately, and new registrations begin on the next dispatch.
    vise_status_t dispatch(double dt_seconds) noexcept;
    // Runs a script-thread lifecycle callback (such as ViceHook plugin reload
    // unload handlers) with native dispatch open on the active script thread.
    template <typename Fn>
    void run_in_script_tick(Fn&& fn)
    {
        const bool previous = in_script_tick_;
        in_script_tick_ = true;
        struct ResetGuard {
            bool& flag;
            bool previous;
            ~ResetGuard() noexcept { flag = previous; }
        } guard{in_script_tick_, previous};
        fn();
    }
    // Copy of the fixed-table tick budget. record/end_frame run inside dispatch
    // and do not allocate; this copy is the only snapshot the host should log.
    vise::PerfBudgetTracker::Snapshot perf_budget() const;
    // Live per-plugin tick timing stats accumulated across dispatch() calls.
    std::vector<PluginTickPerf> plugin_tick_perf() const;
    void reset_plugin_tick_perf() noexcept;
    vise_status_t dispatch_ui(UiTabObserver observer = nullptr,
                              void* observer_context = nullptr) noexcept;
    // Thread-safe per-frame HUD 2D draw dispatch (ABI 1.4). Safe to call from
    // the overlay render thread concurrently with dispatch(). Optional scope
    // callbacks let the overlay save/restore per-callback clip state.
    struct HudCallbackScope {
        void* context = nullptr;
        uint64_t (*save)(void* context) noexcept = nullptr;
        void (*restore)(void* context, uint64_t saved) noexcept = nullptr;
    };
    vise_status_t dispatch_hud(const vise_draw_api_v1* draw,
                               const HudCallbackScope* scope = nullptr) noexcept;
    // Thread-safe game-window keyboard event dispatch (ABI 1.4). Safe to call
    // from the window thread concurrently with dispatch().
    vise_status_t dispatch_key(uint32_t vk_code, bool down, uint32_t modifiers = 0u) noexcept;

    // Native pause menu callback bridge (ABI 1.5, "pause_menu" capability).
    // Passing a non-null backend enables the "pause_menu" capability and binds
    // row lifecycle to the game UI; set_pause_menu_enabled(true) enables pure
    // offline mode with synthetic row ids for tests.
    void set_pause_menu_backend(const PauseMenuBackend* backend) noexcept;
    void set_pause_menu_enabled(bool enabled) noexcept;
    bool pause_menu_enabled() const noexcept;
    // Returns true if a plugin handled the selection/command, false to pass through.
    bool dispatch_pause_select(vise_handle_t handle) noexcept;
    bool dispatch_pause_select_row(uint32_t backend_row_id) noexcept;
    bool dispatch_pause_command(const vise_pause_command_v1& command) noexcept;
    bool dispatch_pause_command_row(uint32_t backend_row_id,
                                    const vise_pause_command_v1& command) noexcept;
    // Clears any active custom page flags when the game rebuilds the pause list.
    void notify_pause_menu_rebuilt() noexcept;
    uint32_t pause_entry_backend_row_id(vise_handle_t handle) const noexcept;

    struct PauseInput {
        enum Button : uint32_t {
            up = 1,
            down = 2,
            accept = 4,
            back = 8,
            click = 16,
            left = 32,
            right = 64,
            lb = 128,
            rb = 256,
        };
        enum class GamepadKind : uint8_t { xbox = 0, playstation = 1, nintendo = 2 };
        uint32_t held = 0;
        uint32_t pad = 0;
        float x = -1, y = -1;
        GamepadKind pad_kind = GamepadKind::xbox;
        bool pad_connected = false;
    };
    struct ViseSettingsValues {
        bool hide_cursor = false;
        bool auto_skip_intro = false;
        bool skip_intro_videos = false;
        bool update_reminder = true;
        uint8_t frame_gen_compat = 0; // 0 = auto, 1 = safe, 2 = off
        bool enable_luau_watch = true;
        bool enable_save_blob = true;
        uint8_t log_level = 2; // 0 = error, 1 = warn, 2 = info, 3 = debug
        bool game_ui_phone = true;
        bool game_ui_text = true;
    };
    struct ViseSettingsBackend {
        void* user = nullptr;
        void (*read)(void* user, ViseSettingsValues* out) noexcept = nullptr;
        bool (*write)(void* user, const ViseSettingsValues& values) noexcept = nullptr;
        bool (*open_native)(void* user) noexcept = nullptr;
    };
    void set_vise_settings_backend(const ViseSettingsBackend* backend) noexcept;
    bool pause_plugins_open() const noexcept { return plugins_open_.load(); }
    bool pause_plugins_child_active() const noexcept
    {
        return plugins_child_active_.load(std::memory_order_acquire);
    }
    bool pause_plugins_native_return_armed() const noexcept
    {
        return plugins_native_return_armed_.load(std::memory_order_acquire);
    }
    bool pause_plugins_transition_mask_active() const noexcept
    {
        return plugins_transition_mask_.load(std::memory_order_acquire);
    }
    void tick_pause_plugins_native_return(bool native_page_open, uint64_t now_ms) noexcept;
    bool capture_pause_input(uint32_t vk, bool pressed, int wheel_delta = 0) noexcept;
    void render_pause_plugins_backdrop(const vise_draw_api_v1& draw) noexcept;
    void render_pause_plugins(const vise_draw_api_v1& draw, PauseInput input,
                              uint64_t now_ms) noexcept;

    // Game function hooks (ABI 1.6, "hooks" capability). Off until the host
    // turns them on, which only a host running inside the game should do: a
    // hook patches the code at the target image's address in this process.
    // hooks_enabled() also needs a target image and Windows x64.
    void set_hooks_enabled(bool enabled) noexcept;
    bool hooks_enabled() const noexcept;

    class Plugin {
    public:
        explicit Plugin(Core& core) noexcept;
        ~Plugin();
        Plugin(const Plugin&) = delete;
        Plugin& operator=(const Plugin&) = delete;

        // Entry and the metadata views belong to the caller's loaded module.
        // Keep the session and its module alive until dispatch returns.
        vise_status_t start(vise_plugin_entry_fn entry,
                            vise_plugin_shutdown_fn shutdown = nullptr) noexcept;
        // A stop from the session's own tick or UI callback finishes after that callback returns.
        void stop() noexcept;
        const vise_plugin_info_v1* info() const noexcept;
        const StartDiagnostic& start_diagnostic() const noexcept;
        const vise::core::FaultReport& last_fault() const noexcept;
        bool faulted() const noexcept;
        // True once this session has hooked a game function. From then on the
        // game may be inside one of its detours at any moment, also after the
        // hook is removed, so its module has to stay loaded.
        bool used_hooks() const noexcept;

    private:
        friend class Core;
        enum class State { stopped, starting, running, stop_requested, stopping };

        void finish(vise_plugin_shutdown_fn shutdown) noexcept;
        void quarantine() noexcept;

        static void VISE_CALL log(void*, vise_log_level_t, vise_str_view_t) noexcept;
        static vise_status_t VISE_CALL register_tick(void*, vise_tick_fn, void*,
                                                       vise_handle_t*) noexcept;
        static vise_status_t VISE_CALL unregister_tick(void*, vise_handle_t) noexcept;
        static vise_status_t VISE_CALL query(void*, vise_str_view_t, int32_t*) noexcept;
        static vise_status_t VISE_CALL register_ui(void*, vise_str_view_t, vise_ui_fn,
                                                     void*, vise_handle_t*) noexcept;
        static vise_status_t VISE_CALL unregister_ui(void*, vise_handle_t) noexcept;
        static vise_status_t VISE_CALL invoke_native(void*, uint64_t,
                                                     vise_native_ctx_v1*) noexcept;
        static vise_status_t VISE_CALL invoke_interface(void*, uint32_t, uint32_t,
                                                        vise_native_ctx_v1*) noexcept;
        static vise_status_t VISE_CALL resolve_native_name(void*, vise_str_view_t,
                                                           uint64_t*) noexcept;
        static vise_status_t VISE_CALL is_menu_open(void*, int32_t*) noexcept;
        static vise_status_t VISE_CALL target_image(void*,
                                                    vise_target_image_info_v1*) noexcept;
        static vise_status_t VISE_CALL subscribe_event(void*, vise_str_view_t, vise_event_fn,
                                                       void*, vise_handle_t*) noexcept;
        static vise_status_t VISE_CALL unsubscribe_event(void*, vise_handle_t) noexcept;
        static vise_status_t VISE_CALL emit_event(void*, vise_str_view_t, vise_str_view_t,
                                                  uint32_t) noexcept;
        static vise_status_t VISE_CALL register_script(void*, vise_script_fn, void*,
                                                       vise_handle_t*) noexcept;
        static vise_status_t VISE_CALL unregister_script(void*, vise_handle_t) noexcept;
        static vise_status_t VISE_CALL script_wait(void*, double) noexcept;
        static vise_status_t VISE_CALL register_hud(void*, vise_hud_fn, void*,
                                                    vise_handle_t*) noexcept;
        static vise_status_t VISE_CALL unregister_hud(void*, vise_handle_t) noexcept;
        static vise_status_t VISE_CALL register_key(void*, vise_key_fn, void*,
                                                    vise_handle_t*) noexcept;
        static vise_status_t VISE_CALL unregister_key(void*, vise_handle_t) noexcept;
        static vise_status_t VISE_CALL register_pause_entry(void*, const vise_pause_entry_desc_v1*,
                                                            vise_handle_t*) noexcept;
        static vise_status_t VISE_CALL unregister_pause_entry(void*, vise_handle_t) noexcept;
        static vise_status_t VISE_CALL set_pause_page_active(void*, vise_handle_t,
                                                             int32_t) noexcept;
        static vise_status_t VISE_CALL return_to_pause_entry(void*, vise_handle_t) noexcept;
        static vise_status_t VISE_CALL register_hook(void*, const vise_hook_desc_v1*,
                                                     vise_handle_t*) noexcept;
        static vise_status_t VISE_CALL unregister_hook(void*, vise_handle_t) noexcept;
        static vise_status_t VISE_CALL read_log(void*, uint64_t, vise_log_line_fn, void*,
                                                uint64_t*) noexcept;

        Core& core_;
        const vise_host_api_v1 api_;
        vise_plugin_info_v1 info_{};
        StartDiagnostic start_diagnostic_{};
        vise::core::FaultReport last_fault_{};
        vise_plugin_shutdown_fn shutdown_ = nullptr;
        std::atomic<State> state_{State::stopped};
        std::atomic<bool> used_hooks_{false};
        uint32_t active_callback_depth_ = 0u;
        uint32_t async_inflight_ = 0u; // HUD/key callbacks running; guarded by async_inflight_mutex_
    };

private:
    struct Slot {
        Plugin* owner = nullptr;
        vise_tick_fn callback = nullptr;
        void* user = nullptr;
        uint32_t generation = 0;
        uint64_t perf_ticks = 0;
        double perf_last_ms = 0.0;
        double perf_max_ms = 0.0;
        double perf_total_ms = 0.0;
    };

    struct UiSlot {
        Plugin* owner = nullptr;
        vise_ui_fn callback = nullptr;
        void* user = nullptr;
        uint32_t generation = 0;
        std::array<char, max_ui_tab_name> tab_name{};
        std::size_t tab_name_len = 0;
    };

    struct EventSlot {
        Plugin* owner = nullptr;
        vise_event_fn callback = nullptr;
        void* user = nullptr;
        uint32_t generation = 0;
        std::array<char, max_event_name> name{};
        std::size_t name_len = 0;
        bool wildcard = false;
    };

    struct QueuedEvent {
        std::string name;
        std::string payload;
        Plugin* sender = nullptr;
        bool exclude_self = false;
    };

    struct ScriptSlot {
        Core* core = nullptr;
        Plugin* owner = nullptr;
        vise_script_fn callback = nullptr;
        void* user = nullptr;
        vise_handle_t fiber_handle{};
        uint32_t generation = 0;
        bool finished = false;
        bool faulted = false;
        vise::core::FaultReport fault_report{};
    };

    struct HudSlot {
        Plugin* owner = nullptr;
        vise_hud_fn callback = nullptr;
        void* user = nullptr;
        uint32_t generation = 0;
    };

    struct KeySlot {
        Plugin* owner = nullptr;
        vise_key_fn callback = nullptr;
        void* user = nullptr;
        uint32_t generation = 0;
    };

    struct PauseSlot {
        Plugin* owner = nullptr;
        vise_pause_select_fn on_select = nullptr;
        vise_pause_command_fn on_command = nullptr;
        void* user = nullptr;
        uint32_t generation = 0;
        uint32_t backend_row_id = 0;
        uint32_t icon_kind = VISE_PAUSE_ICON_DEFAULT;
        uint32_t icon_index = 5u;
        bool direct = false; // default entry placed outside VISE Plugins
        bool top_level = false; // explicit or legacy top-level pause entry
        bool page_active = false;
        std::array<char, max_pause_label> label{};
        std::size_t label_len = 0;
    };

    struct HookSlot {
        Plugin* owner = nullptr; // null with the hook still installed: its plugin is gone
        uint32_t generation = 0;
        uint64_t rva = 0;
        vise::core::EntryHook hook;
    };

    struct AsyncFault {
        Plugin* owner = nullptr;
        const char* prefix = nullptr;
        vise::core::FaultReport report{};
    };

    static void script_fiber_trampoline(void* slot_ptr);

    Slot* find(vise_handle_t handle) noexcept;
    void erase(Slot& slot) noexcept;
    UiSlot* find_ui(vise_handle_t handle) noexcept;
    void erase_ui(UiSlot& slot) noexcept;
    EventSlot* find_event_locked(vise_handle_t handle) noexcept;
    void erase_event_locked(EventSlot& slot) noexcept;
    ScriptSlot* find_script(vise_handle_t handle) noexcept;
    void erase_script(ScriptSlot& slot, bool cancel_fiber) noexcept;
    HudSlot* find_hud_locked(vise_handle_t handle) noexcept;
    void erase_hud_locked(HudSlot& slot) noexcept;
    KeySlot* find_key_locked(vise_handle_t handle) noexcept;
    void erase_key_locked(KeySlot& slot) noexcept;
    PauseSlot* find_pause_locked(vise_handle_t handle) noexcept;
    vise_status_t open_plugins_locked(bool from_child = false) noexcept;
    void sync_plugins_child_active_locked() noexcept;
    PauseSlot* find_pause_by_row_locked(uint32_t backend_row_id) noexcept;
    vise_handle_t pause_handle_for_slot(const PauseSlot& slot) const noexcept;
    uint32_t erase_pause_locked(PauseSlot& slot) noexcept;
    void remove_backend_rows(const std::array<uint32_t, pause_capacity>& rows,
                             std::size_t count) noexcept;
    HookSlot* find_hook_locked(vise_handle_t handle) noexcept;
    vise_handle_t hook_handle_for_slot(const HookSlot& slot) const noexcept;
    vise_status_t add_hook(Plugin& owner, const vise_hook_desc_v1& desc,
                           vise_handle_t& handle) noexcept;
    vise_status_t remove_hook(Plugin& owner, vise_handle_t handle) noexcept;
    void remove_hooks(Plugin& owner) noexcept;
    void record_async_fault(Plugin* owner, const char* prefix,
                            const vise::core::FaultReport& report) noexcept;
    void drain_async_faults() noexcept;
    void begin_async_callback(Plugin& owner) noexcept;
    void end_async_callback(Plugin& owner) noexcept;
    void drain_async_callbacks(Plugin& owner) noexcept;
    void clear(Plugin& owner) noexcept;
    vise_status_t add(Plugin& owner, vise_tick_fn callback, void* user,
                      vise_handle_t& handle) noexcept;
    vise_status_t add_ui(Plugin& owner, vise_str_view_t tab_name, vise_ui_fn callback,
                         void* user, vise_handle_t& handle) noexcept;
    vise_status_t add_event(Plugin& owner, vise_str_view_t name, vise_event_fn callback,
                            void* user, vise_handle_t& handle) noexcept;
    vise_status_t add_script(Plugin& owner, vise_script_fn callback, void* user,
                             vise_handle_t& handle) noexcept;
    void note_script_pool_exhausted() noexcept;
    void log_callback_limit(const char* kind, std::size_t capacity) const noexcept;
    vise_status_t add_hud(Plugin& owner, vise_hud_fn callback, void* user,
                          vise_handle_t& handle) noexcept;
    vise_status_t add_key(Plugin& owner, vise_key_fn callback, void* user,
                          vise_handle_t& handle) noexcept;
    vise_status_t add_pause_entry(Plugin& owner, const vise_pause_entry_desc_v1& desc,
                                  vise_handle_t& handle) noexcept;
    vise_status_t remove_pause_entry(Plugin& owner, vise_handle_t handle) noexcept;
    vise_status_t update_pause_page_state(Plugin& owner, vise_handle_t handle, bool active,
                                          bool restore_focus) noexcept;
    bool invoke_pause_select(Plugin* owner, vise_handle_t handle, vise_pause_select_fn callback,
                             void* user, bool* out_faulted = nullptr) noexcept;
    bool invoke_pause_command(Plugin* owner, vise_handle_t handle, vise_pause_command_fn callback,
                              void* user, const vise_pause_command_v1& command) noexcept;
    vise_status_t emit_event_impl(Plugin* sender, vise_str_view_t name,
                                  vise_str_view_t payload_json, uint32_t flags) noexcept;
    void deliver_event_snapshot(const std::array<vise_handle_t, event_capacity>& pending,
                                std::size_t pending_count, Plugin* sender, bool exclude_self,
                                vise_str_view_t name, vise_str_view_t payload_json) noexcept;
    void drain_event_queue() noexcept;

    std::array<Slot, tick_capacity> slots_{};
    std::array<vise_handle_t, tick_capacity> order_{};
    std::size_t count_ = 0;
    std::array<UiSlot, ui_capacity> ui_slots_{};
    std::array<vise_handle_t, ui_capacity> ui_order_{};
    std::size_t ui_count_ = 0;
    mutable std::mutex event_mutex_;
    std::array<EventSlot, event_capacity> event_slots_{};
    std::array<vise_handle_t, event_capacity> event_order_{};
    std::size_t event_count_ = 0;
    std::vector<QueuedEvent> event_queue_;
    bool event_sync_allowed_ = false;
    std::thread::id script_thread_id_{};
    std::size_t event_emit_depth_ = 0;
    std::array<ScriptSlot, script_capacity> script_slots_{};
    std::size_t script_count_ = 0;
    bool script_pool_warned_ = false;
    bool in_fiber_tick_ = false;
    std::vector<Plugin*> deferred_fiber_stops_;
    mutable std::mutex hud_mutex_;
    std::array<HudSlot, hud_capacity> hud_slots_{};
    std::array<vise_handle_t, hud_capacity> hud_order_{};
    std::size_t hud_count_ = 0;
    mutable std::mutex key_mutex_;
    std::array<KeySlot, key_capacity> key_slots_{};
    std::array<vise_handle_t, key_capacity> key_order_{};
    std::size_t key_count_ = 0;
    mutable std::mutex pause_mutex_;
    std::array<PauseSlot, pause_capacity> pause_slots_{};
    std::size_t pause_count_ = 0;
    uint32_t next_synthetic_pause_row_id_ = 1u;
    bool pause_menu_enabled_ = false;
    PauseMenuBackend pause_backend_{};
    ViseSettingsBackend vise_settings_backend_{};
    uint32_t plugins_row_ = 0;
    std::atomic<bool> plugins_open_{false};
    std::atomic<bool> plugins_child_active_{false};
    std::atomic<bool> plugins_native_return_armed_{false};
    std::atomic<bool> plugins_transition_mask_{false};
    struct PluginsPage {
        vise_handle_t selection{};
        std::size_t first = 0;
        uint32_t previous = 0, pending = 0, repeat = 0;
        int wheel = 0;
        uint64_t repeat_at = 0, opened_at = 0, closing_at = 0, settings_opened_at = 0,
                 settings_tab_at = 0, native_return_at = 0, native_return_closed_at = 0;
        float x = -1, y = -1;
        bool started = false, closing = false, gamepad = false, from_child = false;
        bool settings_selected = false, settings_open = false, settings_loaded = false;
        bool settings_dirty_restart = false, settings_save_failed = false;
        bool native_return_seen_open = false, native_return_settings = false;
        uint8_t settings_tab = 0;
        std::size_t settings_row = 0;
        PauseInput::GamepadKind pad_kind = PauseInput::GamepadKind::xbox;
        ViseSettingsValues settings_values{};
    } plugins_;
    mutable std::mutex hook_mutex_;
    std::array<HookSlot, hook_capacity> hook_slots_{};
    std::size_t hook_count_ = 0;
    std::atomic<bool> hooks_enabled_{false};
    mutable std::mutex async_fault_mutex_;
    std::vector<AsyncFault> async_faults_;
    std::mutex async_inflight_mutex_;
    std::condition_variable async_inflight_cv_;
    // Declared after script_slots_ so suspended fibers tear down before their slot storage.
    vise::core::FiberScheduler fiber_scheduler_{};
    LogSink sink_;
    void* log_context_;
    const vise::core::NativeRegistry* native_registry_ = nullptr;
    std::atomic<const vise::core::LogHistory*> log_history_{nullptr};
    std::atomic<std::size_t> plugin_objects_{0}; // Live Plugin objects; see set_log_history.
    std::atomic<bool> overlay_enabled_{false};
    bool lifecycle_active_ = false;
    bool dispatching_ = false;
    bool in_script_tick_ = false;
    std::atomic<bool> menu_open_{false};
    std::atomic<bool> has_target_image_{false};
    uint64_t target_base_address_ = 0u;
    uint64_t target_image_size_ = 0u;
    uint32_t target_coff_timestamp_ = 0u;
    std::array<char, 64> target_build_{};
    std::size_t target_build_len_ = 0u;
    Plugin* active_callback_owner_ = nullptr;
    vise::PerfBudgetTracker perf_tracker_{};
};

} // namespace vise::offline
