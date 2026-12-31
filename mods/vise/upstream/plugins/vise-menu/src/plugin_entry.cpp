#include "menu_control_pipe.hpp"
#include "menu_ui.hpp"
#include "menu_settings.hpp"
#include "menu_overlay.hpp"
#include "plugin_menu_registry.hpp"
#include "scarlett_runtime.hpp"
#include "trainer.hpp"

#include <vise.hpp>

#include <deque>
#include <memory>
#include <mutex>
#include <optional>
#include <string>
#include <string_view>

#ifdef _WIN32
#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#include <windows.h>
#endif
#if !defined(_WIN32) || defined(PENGVIN_NATIVE)
#include "vise_menu_platform.hpp"

// On PengVIn the menu is linked into vise.dll/libvise.so, which exports vise_core.dll's
// vise_core_set_menu_open itself (vise/src/lib.rs), so it is called directly.
extern "C" void vise_core_set_menu_open(int32_t open);
#endif

namespace {

void notify_core_menu_open(bool open) noexcept {
#if defined(_WIN32) && !defined(PENGVIN_NATIVE)
    using SetMenuOpenFn = void(VISE_CALL*)(int32_t);
    static SetMenuOpenFn fn = []() noexcept -> SetMenuOpenFn {
        HMODULE core_mod = GetModuleHandleW(L"vise_core.dll");
        if (!core_mod) {
            return nullptr;
        }
        return reinterpret_cast<SetMenuOpenFn>(
            GetProcAddress(core_mod, "vise_core_set_menu_open"));
    }();
    if (fn != nullptr) {
        fn(open ? 1 : 0);
    }
#else
    vise_core_set_menu_open(open ? 1 : 0);
#endif
}

struct PluginRuntime {
    const vise_host_api_v1* host = nullptr;
    vise_handle_t tick_handle{};
    vise_handle_t open_event{};
    bool overlay_started = false;

    vise_menu::Trainer trainer;
    vise_menu::MenuUi ui;

    // Cross-thread bridge: script thread queues toasts/settings; overlay thread drains
    // them inside the hud_provider callback right before MenuUi::render().
    std::mutex ui_bridge_mutex;
    std::deque<std::string> pending_toasts;
    std::optional<vise_menu::MenuSettings> pending_settings;

    // Row key bindings (overlay thread only).
    vise_menu::RowBindingPoller row_binding_poller;
    vise_menu::RowKeyBindingSet row_bindings_cache;
    std::uint64_t row_bindings_seen_rev = 0u;
    vise_menu::StartupToggleRunner startup_toggles; // Overlay thread only once it runs.

    // Opt-in local control pipe (disabled by default; managed strictly on the overlay thread
    // once the overlay starts, and stopped after overlay.stop() on shutdown).
    vise_menu::MenuControlPipeServer control_pipe;
    bool control_pipe_synced_once = false;
    bool control_pipe_attempted = false;

    // Last state pushed to Trainer / core from the overlay thread so closed idle
    // frames skip redundant state_mutex_ / hud_mutex_ writes when nothing changed.
    bool state_synced_once = false;
    bool last_sent_open = false;
    bool last_sent_filter = false;
    vise_menu::HoverPreviewSelection last_sent_hover{};
    std::string last_sent_page{};
    vise_menu::GamepadKind last_sent_pad_kind = vise_menu::GamepadKind::None;
    vise_menu::GamepadBackend last_sent_pad_backend = vise_menu::GamepadBackend::None;
    std::string last_sent_pad_name{};

    vise_menu::MenuOverlay overlay;
};

void sync_control_pipe_state(PluginRuntime& rt, bool live_runtime) {
    const bool want = live_runtime && rt.ui.settings().control_pipe_enabled;
    if (want) {
        if (!rt.control_pipe.is_running() && !rt.control_pipe_attempted) {
            rt.control_pipe_attempted = true;
            if (rt.control_pipe.start()) {
                rt.trainer.set_control_pipe_status(true);
                if (rt.host != nullptr) {
                    vise::Host(rt.host).log(
                        VISE_LOG_INFO,
                        std::string("vise-menu: local control pipe active on ") +
                            rt.control_pipe.pipe_name_utf8());
                }
            } else {
                const std::string err = rt.control_pipe.last_error();
                rt.trainer.set_control_pipe_status(false, err);
                if (rt.host != nullptr) {
                    vise::Host(rt.host).log(
                        VISE_LOG_WARN,
                        "vise-menu: local control pipe failed to start: " + err);
                }
            }
        }
    } else {
        rt.control_pipe_attempted = false;
        if (rt.control_pipe.is_running()) {
            rt.control_pipe.stop();
            if (rt.host != nullptr) {
                vise::Host(rt.host).log(VISE_LOG_INFO, "vise-menu: local control pipe stopped");
            }
        }
        rt.trainer.set_control_pipe_status(false);
    }
}
bool async_key_down(int vk) noexcept {
#if defined(_WIN32) && !defined(PENGVIN_NATIVE)
    return vk > 0 && vk < 256 && (GetAsyncKeyState(vk) & 0x8000) != 0;
#else
    // Row key bindings (Ctrl+K), not the menu toggle: PengVIn's hotkey system owns that.
    return vise_menu::platform::key_down(vk);
#endif
}

// Ctrl+K capture while the menu is open. Runs on the overlay thread.
void handle_row_key_capture(PluginRuntime& rt) {
    if (!rt.ui.is_open()) {
        (void)rt.ui.poll_row_binding_keys([](int) { return false; });
        return;
    }
    if (!rt.trainer.is_game_foreground()) {
        return;
    }
    const vise_menu::KeyCaptureResult cap = rt.ui.poll_row_binding_keys(&async_key_down);
    switch (cap.event) {
        case vise_menu::KeyCaptureEvent::Bound:
            (void)rt.trainer.bind_row_key(cap.row_id, cap.label, cap.chord);
            break;
        case vise_menu::KeyCaptureEvent::Cleared:
            rt.ui.push_toast(rt.trainer.clear_row_key_binding(cap.row_id)
                                 ? "Key binding removed: " + vise_menu::tr(cap.label)
                                 : "No key is bound to " + vise_menu::tr(cap.label));
            break;
        case vise_menu::KeyCaptureEvent::Cancelled:
            rt.ui.push_toast("Key binding cancelled");
            break;
        case vise_menu::KeyCaptureEvent::None:
        default:
            break;
    }
}

// Switches the pinned rows on, once per launch, when the script thread is live.
void apply_startup_toggles(PluginRuntime& rt, const vise_menu::HudState& hud) {
    if (rt.startup_toggles.done()) {
        return;
    }
    const bool ready = hud.natives_ready && hud.script_tick_status == vise_menu::ScriptTickStatus::Live;
    const double now = std::chrono::duration<double>(
        std::chrono::steady_clock::now().time_since_epoch()).count();
    const auto missing = rt.startup_toggles.poll(ready, now, [&rt](const std::string& row_id) {
        // Idempotent: a toggle that is already on is left alone.
        return rt.ui.set_toggle_row_by_id(row_id, true).status == vise_menu::RowRunOutcome::Status::Ran;
    });
    if (!missing.empty()) {
        rt.ui.push_toast("ON by default toggle unavailable: " +
                         vise_menu::describe_missing_startup_toggles(
                             missing, [](const std::string& s) { return vise_menu::tr(s); }));
    }
}

// Fires bound rows: one run per press, only while the menu and every prompt are
// closed, the game window has focus and the script thread is live (except
// for releasing our own pause). Rows run on
// this thread through MenuUi, exactly as a menu press would (their callbacks
// queue native work for the script tick).
void fire_row_key_bindings(PluginRuntime& rt, const vise_menu::HudState& hud) {
    const std::uint64_t rev = rt.trainer.row_key_bindings_revision();
    if (rev != rt.row_bindings_seen_rev) {
        rt.row_bindings_cache = rt.trainer.row_key_bindings();
        rt.row_bindings_seen_rev = rev;
    }
    vise_menu::RowBindingFireContext ctx{};
    ctx.enabled = rt.row_bindings_cache.enabled;
    ctx.menu_open = rt.ui.is_open();
    ctx.text_prompt_open = rt.ui.is_filter_active();
    ctx.natives_ready = hud.natives_ready && hud.script_tick_status == vise_menu::ScriptTickStatus::Live;
    ctx.allow_resume = !ctx.natives_ready && rt.trainer.game_paused();
    ctx.in_vehicle = hud.in_vehicle;
    ctx.foreground = ctx.enabled && !rt.row_bindings_cache.items.empty() && rt.trainer.is_game_foreground();
    const vise_menu::RowBindingPollResult res =
        rt.row_binding_poller.poll(rt.row_bindings_cache.items, ctx, &async_key_down);
    for (const std::size_t i : res.fired) {
        const vise_menu::RowKeyBinding& b = rt.row_bindings_cache.items[i];
        const vise_menu::RowRunOutcome out = rt.ui.run_row_by_id(b.row_id);
        switch (out.status) {
            case vise_menu::RowRunOutcome::Status::Ran:
                if (out.kind == vise_menu::RowKind::Toggle) {
                    rt.ui.push_toast(vise_menu::tr(out.label) + ": " + vise_menu::tr(out.toggle_state ? "ON" : "OFF"));
                } else if (!out.choice_label.empty()) {
                    rt.ui.push_toast(vise_menu::tr(out.label) + ": " + vise_menu::tr(out.choice_label));
                } else {
                    rt.ui.push_toast(vise_menu::tr(out.label));
                }
                break;
            case vise_menu::RowRunOutcome::Status::NotFound:
            case vise_menu::RowRunOutcome::Status::NotBindable:
                rt.ui.push_toast("Key binding unavailable: " +
                                 vise_menu::tr(b.label.empty() ? b.row_id : b.label));
                break;
            case vise_menu::RowRunOutcome::Status::NoBuilder:
            default:
                break;
        }
    }
    for (const std::size_t i : res.wrong_state) {
        const vise_menu::RowKeyBinding& b = rt.row_bindings_cache.items[i];
        rt.ui.push_toast(vise_menu::tr(b.label.empty() ? b.row_id : b.label) + ": " +
                         vise_menu::tr(vise_menu::bind_condition_label(b.condition)));
    }
}

std::unique_ptr<PluginRuntime> g_runtime;

void VISE_CALL on_open_request(void* user, vise_str_view_t, vise_str_view_t) {
    auto& rt = *static_cast<PluginRuntime*>(user);
    if (rt.trainer.is_game_foreground()) {
        rt.ui.request_open();
    }
}

void VISE_CALL on_script_tick(void* user, double dt_seconds) {
    auto* rt = static_cast<PluginRuntime*>(user);
    if (rt == nullptr) {
        return;
    }
    try {
        rt->trainer.on_script_tick(dt_seconds);
    } catch (...) {
    }
}

} // namespace

VISE_PLUGIN_ENTRY(const vise_host_api_v1* host, vise_plugin_info_v1* info) {
    try {
        vise::Host api(host);
        const auto checked = api.check();
        if (checked != VISE_OK) {
            return checked;
        }

        const auto filled = vise::fill_info(info, "vise-menu", VISE_RELEASE_VERSION, "VISE");
        if (filled != VISE_OK) {
            return filled;
        }

        if (g_runtime != nullptr) {
            return VISE_ERR_ALREADY_REGISTERED;
        }

        auto rt = std::make_unique<PluginRuntime>();
        rt->host = host;
        rt->trainer.attach_host(host);

        const auto initial_settings = rt->trainer.load_settings();
        rt->ui.set_settings(initial_settings);
        rt->startup_toggles = vise_menu::StartupToggleRunner(rt->trainer.startup_toggles());
        rt->ui.set_page_builder([raw = rt.get()](const std::string& menu_id) {
            return raw->trainer.build_page(menu_id);
        });

        rt->ui.set_startup_pin_handler([raw = rt.get()](const vise_menu::StartupToggle& row) {
            raw->trainer.toggle_startup_pin(row);
        }, [raw = rt.get()](std::string_view row_id) {
            return raw->trainer.is_startup_pinned(row_id);
        });

        rt->ui.set_action_observer([raw = rt.get()] {
            raw->trainer.warn_if_waiting_for_script();
        });

        rt->trainer.set_toast_sink([raw = rt.get()](std::string msg) {
            std::lock_guard<std::mutex> lk(raw->ui_bridge_mutex);
            if (raw->pending_toasts.size() >= 8u) {
                raw->pending_toasts.pop_front();
            }
            raw->pending_toasts.push_back(std::move(msg));
            vise_menu::global_overlay_input_state().set_fast_hud_poll(true);
        });

        rt->trainer.set_settings_sink([raw = rt.get()](const vise_menu::MenuSettings& s) {
            std::lock_guard<std::mutex> lk(raw->ui_bridge_mutex);
            raw->pending_settings = s;
            vise_menu::global_overlay_input_state().set_fast_hud_poll(true);
        });

        const auto tick_status = api.register_tick(&on_script_tick, rt.get(), &rt->tick_handle);
        if (tick_status != VISE_OK) {
            rt->trainer.set_toast_sink({});
            rt->trainer.set_settings_sink({});
            rt->trainer.detach_host();
            return tick_status;
        }

        // Only start the overlay when live game natives are available.
        // Offline hosts (such as vise_menu_offline_smoke) suppress the overlay cleanly.
        if (api.has_natives()) {
            auto hud_provider = [raw = rt.get()]() -> vise_menu::HudState {
                std::deque<std::string> toasts;
                std::optional<vise_menu::MenuSettings> new_settings;
                {
                    std::lock_guard<std::mutex> lk(raw->ui_bridge_mutex);
                    toasts.swap(raw->pending_toasts);
                    new_settings.swap(raw->pending_settings);
                }
                if (!raw->control_pipe_synced_once) {
                    raw->control_pipe_synced_once = true;
                    sync_control_pipe_state(*raw, true);
                }
                if (new_settings.has_value()) {
                    const bool prev_pipe = raw->ui.settings().control_pipe_enabled;
                    raw->ui.set_settings(*new_settings);
                    if (new_settings->control_pipe_enabled != prev_pipe) {
                        raw->control_pipe_attempted = false;
                    }
                    sync_control_pipe_state(*raw, true);
                }
                for (auto& t : toasts) {
                    raw->ui.push_toast(std::move(t));
                }
                handle_row_key_capture(*raw);
                const bool cur_open = raw->ui.is_open();
                const bool cur_filter = raw->ui.is_filter_active();
                if (!raw->state_synced_once || cur_open != raw->last_sent_open ||
                    cur_filter != raw->last_sent_filter) {
                    raw->trainer.set_menu_input_state(cur_open, cur_filter);
                    vise_menu::global_plugin_menu_registry().set_menu_open(cur_open);
                    notify_core_menu_open(cur_open);
                    raw->last_sent_open = cur_open;
                    raw->last_sent_filter = cur_filter;
                }
                const auto cur_hover = raw->ui.hover_preview_selection();
                if (!raw->state_synced_once || cur_hover != raw->last_sent_hover) {
                    raw->trainer.set_hover_preview_selection(cur_hover);
                    raw->last_sent_hover = cur_hover;
                }
                const std::string cur_page = cur_open ? raw->ui.current_menu_id() : std::string{};
                if (!raw->state_synced_once || cur_page != raw->last_sent_page) {
                    raw->trainer.set_open_menu_page(cur_page);
                    raw->last_sent_page = cur_page;
                }
                const auto cur_pad_kind = raw->ui.active_gamepad_kind();
                const auto cur_pad_backend = raw->ui.active_gamepad_backend();
                const std::string cur_pad_name = raw->ui.active_gamepad_name();
                if (!raw->state_synced_once || cur_pad_kind != raw->last_sent_pad_kind ||
                    cur_pad_backend != raw->last_sent_pad_backend ||
                    cur_pad_name != raw->last_sent_pad_name) {
                    raw->trainer.set_active_gamepad_info(cur_pad_kind, cur_pad_backend, cur_pad_name);
                    raw->last_sent_pad_kind = cur_pad_kind;
                    raw->last_sent_pad_backend = cur_pad_backend;
                    raw->last_sent_pad_name = cur_pad_name;
                }
                raw->state_synced_once = true;
                vise_menu::HudState hud = raw->trainer.hud_snapshot();
                fire_row_key_bindings(*raw, hud);
                apply_startup_toggles(*raw, hud);
                const bool pipe_running = raw->control_pipe.is_running();
                const std::string pipe_name = pipe_running
                    ? raw->control_pipe.pipe_name_utf8()
                    : std::string(vise_menu::kControlPipeNameUtf8);
                (void)raw->control_pipe.dispatcher().drain_pending(
                    [&](const vise_menu::ControlPipeRequest& req) {
                        return vise_menu::execute_control_pipe_request(
                            req, raw->ui, raw->trainer, hud, pipe_running, pipe_name);
                    });
                bool keep_fast = pipe_running || !raw->startup_toggles.done() ||
                    (raw->row_bindings_cache.enabled && !raw->row_bindings_cache.items.empty());
                if (!keep_fast) {
                    std::lock_guard<std::mutex> lk(raw->ui_bridge_mutex);
                    keep_fast = !raw->pending_toasts.empty() || raw->pending_settings.has_value();
                }
                vise_menu::global_overlay_input_state().set_fast_hud_poll(keep_fast);
                return hud;
            };

            auto on_quick_waypoint = [raw = rt.get()]() {
                raw->trainer.trigger_quick_waypoint();
            };

            // When the overlay worker ends for any reason (stop() or its window closed
            // from outside), nothing reports the menu as open any more.
            auto on_overlay_exit = [raw = rt.get()]() {
                vise_menu::global_overlay_input_state().clear_publisher();
                vise_menu::global_overlay_input_state().set_fast_hud_poll(false);
                raw->control_pipe.dispatcher().cancel_all();
                raw->trainer.set_menu_input_state(false, false);
                raw->trainer.resume_game();
                raw->trainer.set_hover_preview_selection({});
                raw->trainer.set_open_menu_page({});
                vise_menu::global_plugin_menu_registry().set_menu_open(false);
                notify_core_menu_open(false);
                raw->state_synced_once = false;
            };

            rt->overlay_started = rt->overlay.start(&rt->ui, std::move(hud_provider), std::move(on_quick_waypoint),
                                                    std::move(on_overlay_exit), host);
            if (rt->overlay_started) {
                (void)api.subscribe_event("vise.menu.open", &on_open_request, rt.get(), &rt->open_event);
                std::string reason_suffix;
                if (const char* reason = rt->overlay.backend_reason(); reason != nullptr && reason[0] != '\0') {
                    reason_suffix = std::string(" [") + reason + "]";
                }
                api.log(VISE_LOG_INFO, std::string("vise-menu loaded (live ") + rt->overlay.backend() +
                                            (rt->overlay.is_running() ? " overlay active" : " overlay starting") +
                                            reason_suffix + "; press " +
                                            std::string(vise_menu::menu_toggle_key_label(rt->ui.settings().toggle_vk)) + ")");
            } else {
                api.log(VISE_LOG_WARN, "vise-menu loaded (live natives active, overlay failed to start)");
            }
        } else {
            api.log(VISE_LOG_INFO, "vise-menu loaded (offline mode; overlay suppressed)");
        }

        // Wire menu_ext ABI 1.3 row control hooks before publishing g_runtime.
        vise_menu::global_plugin_menu_registry().set_row_control_hooks(
            [raw = rt.get()](std::string_view row_id) -> vise_status_t {
                if (!raw->overlay_started) {
                    return VISE_ERR_UNAVAILABLE;
                }
                const auto res = raw->ui.enqueue_dev_action("run", row_id);
                if (res == vise::menu::DevActionEnqueueResult::Accepted) {
                    return VISE_OK;
                }
                if (res == vise::menu::DevActionEnqueueResult::DroppedFull) {
                    return VISE_ERR_OUT_OF_MEMORY;
                }
                return VISE_ERR_INVALID_ARG;
            },
            [raw = rt.get()](std::string_view row_id, bool& out_enabled) -> vise_status_t {
                return raw->trainer.get_row_toggle_state(row_id, out_enabled);
            });

        g_runtime = std::move(rt);
        return VISE_OK;
    } catch (...) {
        return VISE_ERR_INTERNAL;
    }
}

VISE_PLUGIN_SHUTDOWN(const vise_host_api_v1* host) {
    try {
        if (!g_runtime) {
            return;
        }

        auto rt = std::move(g_runtime);

        // Teardown order prevents UAF and start/stop races:
        //   1. Detach menu_ext 1.3 hooks (unique_lock drains in-flight external calls).
        //   2. Cancel pending control pipe dispatcher ops so any pipe waiter unblocks.
        //   3. Stop overlay (joins overlay thread so hud_provider never runs again).
        //   4. Stop control pipe worker and close pipe handles.
        vise_menu::global_plugin_menu_registry().clear_row_control_hooks();
        rt->control_pipe.dispatcher().cancel_all();

        // Stop the overlay unconditionally so no render callback accesses MenuUi or Trainer during teardown.
        rt->overlay.stop();
        rt->overlay_started = false;
        vise_menu::global_overlay_input_state().clear_publisher();
        vise_menu::global_overlay_input_state().set_fast_hud_poll(false);
        rt->control_pipe.stop();
        rt->trainer.set_control_pipe_status(false);
        vise_menu::global_plugin_menu_registry().set_menu_open(false);
        notify_core_menu_open(false);
        vise_menu::global_plugin_menu_registry().clear();

        const vise_host_api_v1* active_host = host ? host : rt->host;
        if (active_host != nullptr) {
            vise::Host api(active_host);
            if (vise_handle_valid(rt->open_event)) {
                (void)api.unsubscribe_event(rt->open_event);
            }
            if (vise_handle_valid(rt->tick_handle)) {
                api.unregister_tick(rt->tick_handle);
                rt->tick_handle = {};
            }
        } else {
            rt->tick_handle = {};
        }

        rt->trainer.set_toast_sink({});
        rt->trainer.set_settings_sink({});
        rt->trainer.shutdown_restore();
        const bool retain_runtime = rt->trainer.has_pinned_async_tasks();
        const bool retain_module = retain_runtime || vise_menu::scarlett::has_retired_async_tasks();
        rt->trainer.detach_host();

        if (retain_module) {
#ifdef _WIN32
            HMODULE pinned_mod = nullptr;
            (void)GetModuleHandleExW(
                GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_PIN,
                reinterpret_cast<LPCWSTR>(&notify_core_menu_open),
                &pinned_mod);
#endif
        }
        if (retain_runtime) {
            (void)rt.release();
        }

        if (active_host != nullptr) {
            vise::Host(active_host).log(
                VISE_LOG_INFO,
                retain_module ? "vise-menu shutdown complete; module retained for async task safety"
                              : "vise-menu unloaded cleanly");
        }
    } catch (...) {
    }
}

extern "C" {

VISE_PLUGIN_EXPORT bool VISE_CALL vise_menu_dx12_install_pending() noexcept {
    return g_runtime && g_runtime->overlay.dx12_install_pending();
}

VISE_PLUGIN_EXPORT const vise_menu_ext_v1* VISE_CALL vise_menu_get_ext_v1(void) {
    return vise_menu::global_plugin_menu_ext_v1();
}

VISE_PLUGIN_EXPORT vise_status_t VISE_CALL vise_menu_register_submenu(
    const char* page_id,
    const char* title,
    const char* description,
    vise_menu_ext_handle_t* out_handle) {
    return vise_menu::plugin_menu_abi_trampolines::ext_register_submenu(
        page_id, title, description, out_handle);
}

VISE_PLUGIN_EXPORT vise_status_t VISE_CALL vise_menu_unregister_submenu(
    vise_menu_ext_handle_t handle) {
    return vise_menu::plugin_menu_abi_trampolines::ext_unregister_submenu(handle);
}

VISE_PLUGIN_EXPORT vise_status_t VISE_CALL vise_menu_register_action(
    const char* page_id,
    const char* label,
    const char* description,
    vise_menu_action_fn fn,
    void* user,
    vise_menu_ext_handle_t* out_handle) {
    return vise_menu::plugin_menu_abi_trampolines::ext_register_action(
        page_id, label, description, fn, user, out_handle);
}

VISE_PLUGIN_EXPORT vise_status_t VISE_CALL vise_menu_register_toggle(
    const char* page_id,
    const char* label,
    const char* description,
    int32_t initial_value,
    vise_menu_toggle_fn fn,
    void* user,
    vise_menu_ext_handle_t* out_handle) {
    return vise_menu::plugin_menu_abi_trampolines::ext_register_toggle(
        page_id, label, description, initial_value, fn, user, out_handle);
}

VISE_PLUGIN_EXPORT vise_status_t VISE_CALL vise_menu_unregister_item(
    vise_menu_ext_handle_t handle) {
    return vise_menu::plugin_menu_abi_trampolines::ext_unregister_item(handle);
}

VISE_PLUGIN_EXPORT vise_status_t VISE_CALL vise_menu_set_toggle_state(
    vise_menu_ext_handle_t handle,
    int32_t enabled) {
    return vise_menu::plugin_menu_abi_trampolines::ext_set_toggle_state(handle, enabled);
}

VISE_PLUGIN_EXPORT vise_status_t VISE_CALL vise_menu_dev_state(
    char* out_json,
    size_t out_cap,
    size_t* out_len) {
    if (out_len == nullptr) {
        return VISE_ERR_INVALID_ARG;
    }
    if (!g_runtime) {
        *out_len = 0u;
        return VISE_ERR_UNAVAILABLE;
    }
    try {
        g_runtime->trainer.note_dev_state_requested();
        const std::string json = g_runtime->trainer.dev_state_json();
        *out_len = json.size();
        if (out_json == nullptr || out_cap < json.size() + 1u) {
            return VISE_ERR_OUT_OF_MEMORY;
        }
        std::memcpy(out_json, json.data(), json.size());
        out_json[json.size()] = '\0';
        return VISE_OK;
    } catch (...) {
        *out_len = 0u;
        return VISE_ERR_INTERNAL;
    }
}

VISE_PLUGIN_EXPORT vise_status_t VISE_CALL vise_menu_dev_action(
    const char* kind,
    const char* key) {
    if (kind == nullptr || kind[0] == '\0') {
        return VISE_ERR_INVALID_ARG;
    }
    if (!g_runtime) {
        return VISE_ERR_UNAVAILABLE;
    }
    try {
        const auto res = g_runtime->ui.enqueue_dev_action(
            std::string_view(kind),
            key ? std::string_view(key) : std::string_view{});
        if (res == vise::menu::DevActionEnqueueResult::Accepted)
            return VISE_OK;
        if (res == vise::menu::DevActionEnqueueResult::DroppedFull)
            return VISE_ERR_OUT_OF_MEMORY;
        return VISE_ERR_INVALID_ARG;
    } catch (...) {
        return VISE_ERR_INTERNAL;
    }
}

} // extern "C"
