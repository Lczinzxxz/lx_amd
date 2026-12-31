// PengVIn port: core_dll.cpp's side of the ViceHook compatibility bridge.
//
// Windows: vise_core.dll preloads ViceHook.dll (ViceHookHostAttachment), fills
// vise_vh_compat_services_v1, and its PluginManager loads ViceHook plugins (.asi), calling the
// bridge's record_plugin, on_load and before_unload around them. Here the bridge is part of
// libvise.so and a ViceHook plugin is a .so that links vicehook_shim.cpp and registers through
// vise-bridge with four entry points: bind (gets the export table), attach and detach (its
// DllMain's DLL_PROCESS_ATTACH and DLL_PROCESS_DETACH work) and ViceHookOnLoad.

#include "vicehook_host_platform.hpp"

#include "pengvin_host.hpp"
#include "vicehook_platform.hpp"

#include <vicehook/dispatch.h>
#include <vise/compat/vicehook_bridge.h>
#include <vise/fault_guard.hpp>
#include <vise/game_ui.hpp>
#include <vise/game_ui_runtime.hpp>
#include <vise/native_items.hpp>
#include <vise/native_registry.hpp>
#include <vise/native_store.hpp>

#ifdef _WIN32
#  include <windows.h>
#else
#  include <dlfcn.h>
#endif

#include <array>
#include <atomic>
#include <map>
#include <memory>
#include <mutex>
#include <string>
#include <vector>

extern "C" {
vise_status_t VISE_CALL vise_compat_vicehook_init(const vise_host_api_v1* host, vise_plugin_info_v1* info);
void VISE_CALL vise_compat_vicehook_shutdown(const vise_host_api_v1* host);
int VISE_CALL vise_compat_vicehook_configure(const vise_vh_compat_services_v1* services,
                                             vise_vh_compat_control_v1* control);
void VISE_CALL vise_compat_vicehook_set_native_exists(vise_compat_native_exists_fn fn, void* ctx);
}

extern "C" {
// pengvin_vise.cpp: the game UI table, and vise_core_get_gameui_api's copy of it.
const void* pengvin_vise_get_gameui_api_v1() noexcept;
int32_t pengvin_vise_get_gameui_api(void* out_api, uint32_t api_size) noexcept;
// pengvin_vise.cpp: core's story save hold, which it arms on the two save natives and replays.
uint32_t pengvin_vise_hold_story_saves(uint32_t ms) noexcept;
void pengvin_vise_drop_story_saves(uint32_t bits) noexcept;
// pengvin_vise.cpp: Story Flow's run toggle on the script thread dispatch runs on.
int pengvin_vise_set_flow_running(int run) noexcept;
}

namespace vise::port::vicehook {
namespace {

constexpr uint32_t kErrorDllInitFailed = 1114u; // ERROR_DLL_INIT_FAILED: DllMain refused or faulted

// The export table plugins call through (vicehook_shim.cpp).
const vise_vh_dispatch_v1& dispatch_table() noexcept
{
    static const vise_vh_dispatch_v1 table = [] {
        vise_vh_dispatch_v1 t{};
        t.size = sizeof(t);
        t.count = VISE_VH_DISPATCH_V1_COUNT;
#define VISE_VH_FILL(ret, name, params, args) t.name = &::name;
        VISE_VH_DISPATCH_V1(VISE_VH_FILL)
#undef VISE_VH_FILL
        return t;
    }();
    return table;
}

struct Plugin {
    std::string name;
    std::string dir;
    vise_vh_bind_fn bind = nullptr;
    vise_vh_module_fn attach = nullptr;
    vise_vh_module_fn detach = nullptr;
    vise_vh_on_load_entry_fn on_load = nullptr;
    HMODULE module = nullptr;
    std::string leaf;
    bool started = false;
    bool attached = false;
};

struct NativeTap {
    std::mutex mutex;
    vise_vh_native_post_fn post = nullptr;
    void* post_ctx = nullptr;
    std::map<uint64_t, uint64_t> handles; // native id -> host watch handle
    std::vector<uint64_t> retired;        // unwatched outside the watch callbacks
};

struct State {
    vise::offline::Core* core = nullptr;
    vise::core::GameUiRuntime* game_ui = nullptr;
    const vise_anim_pose_api_v1* anim_pose = nullptr;
    std::unique_ptr<vise::offline::Core::Plugin> session;
    vise_vh_compat_control_v1 control{};
    vise_vh_compat_services_v1 services{};
    std::string layer;
    std::string patterns;
    std::atomic<bool> live{false};
    std::atomic<bool> reload_requested{false};
    uintptr_t autosave_slot = 0u;

    std::mutex plugins_mutex;
    std::vector<std::unique_ptr<Plugin>> plugins;

    NativeTap tap;
};

State& state()
{
    static State s;
    return s;
}

thread_local const pengvin_overlay_t* tls_hud_surface = nullptr;

void log(vise_log_level_t level, const std::string& text) noexcept
{
    if (auto* core = state().core)
        core->log(level, text);
}

// --- guarded calls into plugin code ---

template <class F>
bool guarded(F&& body) noexcept
{
    return vise::compat::vh_platform::guarded_call(std::forward<F>(body));
}

bool host_read(uintptr_t address, void* out, size_t size) noexcept
{
    const auto* h = pengvin_vise_host();
    return h && h->memory.read && h->memory.read(address, static_cast<uint8_t*>(out), size);
}

// core_dll.cpp autosave_running: 1.0.2.1 checks job->state == 1 before accepting another autosave.
int autosave_running_now() noexcept
{
    const uintptr_t slot = state().autosave_slot;
    uintptr_t job = 0u;
    if (!slot || !host_read(slot, &job, sizeof(job)))
        return -1;
    if (!job)
        return 0;
    uint32_t value = 0u;
    return host_read(job + 8u, &value, sizeof(value)) ? (value == 1u ? 1 : 0) : -1;
}

// --- nativeWatch delivery (core_dll.cpp vh_native_watch_bind, through ABI 1.6 native watches) ---

void tap_post(uintptr_t user, uint64_t hash, const uint64_t* args, uint32_t argc, const uint64_t* results)
{
    auto& tap = state().tap;
    vise_vh_native_post_fn post = nullptr;
    void* post_ctx = nullptr;
    {
        std::lock_guard lock(tap.mutex);
        if (!tap.handles.contains(static_cast<uint64_t>(user)))
            return;
        post = tap.post;
        post_ctx = tap.post_ctx;
    }
    if (post)
        post(post_ctx, hash, args, argc, results ? results[0] : 0u);
}

int VISE_CALL native_watch_tap(void*, uint64_t id, int add, vise_vh_native_post_fn post, void* post_ctx)
{
    if (id == 0u)
        return 0;
    const auto* h = PENGVIN_VISE_HOST_WITH(native_watch);
    if (!h || !h->native_watch.watch || !h->native_watch.unwatch)
        return 0;
    auto& tap = state().tap;
    std::lock_guard lock(tap.mutex);
    if (add) {
        if (!post)
            return 0;
        tap.post = post;
        tap.post_ctx = post_ctx;
        if (tap.handles.contains(id))
            return 1;
        pengvin_native_watch_desc_t desc{};
        desc.size = sizeof(desc);
        desc.hash = id;
        desc.post = &tap_post;
        desc.user = static_cast<uintptr_t>(id);
        const uint64_t handle = h->native_watch.watch(h->native_watch.ctx, &desc);
        if (handle == 0u)
            return 0;
        try {
            tap.handles.emplace(id, handle);
        } catch (...) {
            tap.retired.push_back(handle);
            return 0;
        }
        return 1;
    }
    if (const auto it = tap.handles.find(id); it != tap.handles.end()) {
        try {
            tap.retired.push_back(it->second);
        } catch (...) {
        }
        tap.handles.erase(it);
    }
    if (tap.handles.empty()) {
        tap.post = nullptr;
        tap.post_ctx = nullptr;
    }
    return 1;
}

void unwatch_retired() noexcept
{
    const auto* h = PENGVIN_VISE_HOST_WITH(native_watch);
    auto& tap = state().tap;
    std::vector<uint64_t> retired;
    {
        std::lock_guard lock(tap.mutex);
        retired.swap(tap.retired);
    }
    if (!h || !h->native_watch.unwatch)
        return;
    for (const uint64_t handle : retired)
        (void)h->native_watch.unwatch(h->native_watch.ctx, handle);
}

// --- services (core_dll.cpp ~8304-8424) ---

int VISE_CALL svc_native_count(void* ctx)
{
    const auto* core = static_cast<State*>(ctx)->core;
    const auto* registry = core ? core->native_registry() : nullptr;
    return registry ? static_cast<int>(registry->count()) : 0;
}

void VISE_CALL svc_wake_reload_worker(void* ctx)
{
    static_cast<State*>(ctx)->reload_requested.store(true, std::memory_order_release);
}

int VISE_CALL svc_mission_flag(void*)
{
    const auto* ui = static_cast<const vise_gameui_api_v1*>(pengvin_vise_get_gameui_api_v1());
    int32_t flag = 0;
    return ui && ui->mission_flag_get && ui->mission_flag_get(ui->ctx, &flag) == VISE_OK ? flag : -1;
}

uint32_t VISE_CALL svc_hold_saves(void*, uint32_t ms)
{
    return pengvin_vise_hold_story_saves(ms);
}

void VISE_CALL svc_drop_saves(void*, uint32_t bits)
{
    pengvin_vise_drop_story_saves(bits);
}

int VISE_CALL svc_set_flow_running(void*, int run)
{
    return pengvin_vise_set_flow_running(run);
}

int VISE_CALL svc_autosave_running(void*)
{
    return autosave_running_now();
}

int VISE_CALL svc_draw_image(void*, vise_str_view_t path, float x, float y, float w, float h, float r, float g,
                             float b, float a)
{
    const pengvin_overlay_t* surface = tls_hud_surface;
    if (!surface || !surface->image || !path.data || path.len == 0u)
        return 0;
    return surface->image(surface->ctx, pengvin_utf8_t{reinterpret_cast<const uint8_t*>(path.data), path.len},
                          x, y, w, h, r, g, b, a)
               ? 1
               : 0;
}

int VISE_CALL svc_get_gameui_api(void*, void* out_api, uint32_t api_size)
{
    return pengvin_vise_get_gameui_api(out_api, api_size);
}

const vise_anim_pose_api_v1* VISE_CALL svc_get_anim_pose_api(void* ctx)
{
    return static_cast<State*>(ctx)->anim_pose;
}

int VISE_CALL svc_phone_reminders(void* ctx, VhPhoneReminder* out, int cap)
{
    auto* const game_ui = static_cast<State*>(ctx)->game_ui;
    if (!game_ui || !game_ui->phone_ready.load(std::memory_order_acquire))
        return 0;
    if (cap < 0 || (cap && !out))
        return -1;
    vise::core::GameUiRuntime::ReminderCard card{};
    const int limit = std::min(cap, static_cast<int>(card.items.size()));
    const int count = vise::core::game_ui_phone_reminders(*game_ui, card.items.data(), limit);
    for (int i = 0; i < std::min(limit, count); ++i) {
        const auto& row = card.items[static_cast<size_t>(i)];
        out[i] = {row.source, row.title, row.action, row.kind};
    }
    return count;
}

int VISE_CALL svc_pause_row_state(void* ctx, uint64_t handle, int* out_ready, int* out_in_list, int* out_focused)
{
    auto* const st = static_cast<State*>(ctx);
    if (!st || !st->core || !st->game_ui)
        return 0;
    const vise_handle_t packed{
        static_cast<uint32_t>(handle & 0xFFFFFFFFu),
        static_cast<uint32_t>(handle >> 32u)};
    uint32_t row_id = st->core->pause_entry_backend_row_id(packed);
    if (row_id == 0u && handle <= 0xFFFFFFFFull)
        row_id = static_cast<uint32_t>(handle);
    bool ready = false, in_list = false, focused = false;
    const bool found = vise::core::game_ui_pause_row_state(*st->game_ui, row_id, ready, in_list, focused);
    if (out_ready)
        *out_ready = ready ? 1 : 0;
    if (out_in_list)
        *out_in_list = in_list ? 1 : 0;
    if (out_focused)
        *out_focused = focused ? 1 : 0;
    return found ? 1 : 0;
}

uint32_t VISE_CALL svc_radio_station_key(void* ctx, uint32_t station_id)
{
    if (!ctx)
        return 0u;
    auto* const game_ui = static_cast<State*>(ctx)->game_ui;
    return game_ui ? vise::core::game_ui_radio_station_key(*game_ui, station_id) : 0u;
}

int VISE_CALL svc_item_info_add(void*, uint32_t new_key, uint32_t clone_key)
{
    return vise::core::native_item_info_add(new_key, clone_key) ? 1 : 0;
}

int VISE_CALL svc_item_info_remove(void*, uint32_t key)
{
    return vise::core::native_item_info_remove(key) ? 1 : 0;
}

int VISE_CALL svc_item_info_has(void*, uint32_t key)
{
    return vise::core::native_item_info_has(key);
}

int VISE_CALL svc_wardrobe_items(void*, uint32_t* out, int cap)
{
    return vise::core::native_wardrobe_items(out, cap);
}

int VISE_CALL svc_item_price_add(void*, uint32_t item, uint32_t like)
{
    return vise::core::native_store_price_clone(item, like) ? 1 : 0;
}

int VISE_CALL svc_item_price_remove(void*, uint32_t item)
{
    return vise::core::native_store_price_remove(item) ? 1 : 0;
}

int VISE_CALL svc_item_price_has(void*, uint32_t item)
{
    return vise::core::native_store_price_has(item);
}

int VISE_CALL query_native_exists(void* ctx, uint64_t hash)
{
    const auto* core = static_cast<State*>(ctx)->core;
    const auto* registry = core ? core->native_registry() : nullptr;
    return registry && registry->contains(hash) ? 1 : 0;
}

std::string launcher_layer()
{
#ifdef _WIN32
    wchar_t buf[MAX_PATH * 4u]{};
    const DWORD len = ::GetModuleFileNameW(nullptr, buf, static_cast<DWORD>(std::size(buf)));
    if (len == 0u || len >= std::size(buf))
        return "VISE";
    const auto exe = std::filesystem::path(buf).filename().string();
    return exe.empty() ? "VISE" : ("VISE (" + exe + ")");
#else
    std::error_code ec;
    const auto exe = std::filesystem::read_symlink("/proc/self/exe", ec);
    if (ec || exe.filename().empty())
        return "VISE";
    return "VISE (" + exe.filename().string() + ")";
#endif
}

// The autosave job check, as core_dll.cpp does it for 1.0.2.1.
uintptr_t verified_autosave_slot(const pengvin_host_api_t* h) noexcept
{
    static constexpr std::array<uint8_t, 13> kCheck{0x48, 0x8B, 0x0D, 0x8D, 0x71, 0xFF, 0x04,
                                                    0xB0, 0x01, 0x83, 0x79, 0x08, 0x01};
    if (!h || h->title_base == 0u || h->title_timestamp != 0x6AF783D4u)
        return 0u;
    std::array<uint8_t, kCheck.size()> code{};
    if (!host_read(static_cast<uintptr_t>(h->title_base) + 0x028BB4ECu, code.data(), code.size()) ||
        code != kCheck)
        return 0u;
    return static_cast<uintptr_t>(h->title_base) + 0x078B2680u;
}

// --- plugins (PluginManager::load / reload_vicehook / unload around a ViceHook plugin) ---

bool attach_plugin(State& s, Plugin& p) noexcept
{
    bool ok = false;
    const bool clean = guarded([&] { ok = p.attach != nullptr; if (ok) p.attach(p.module); });
    if (!clean || !ok) {
        // A DllMain that failed leaves no module behind: drop what it registered.
        if (s.control.before_unload)
            s.control.before_unload(p.module);
        return false;
    }
    if (p.on_load && s.control.on_load)
        s.control.on_load(p.on_load);
    return true;
}

void record(State& s, const Plugin& p, uint32_t error) noexcept
{
    if (s.control.record_plugin)
        s.control.record_plugin(vise_str_view_t{p.leaf.data(), p.leaf.size()}, error);
}

void unload_plugin(State& s, Plugin& p) noexcept
{
    if (!p.attached)
        return;
    if (s.control.before_unload)
        s.control.before_unload(p.module);
    if (p.detach)
        (void)guarded([&] { p.detach(p.module); });
    p.attached = false;
}

void start_plugin(State& s, Plugin& p) noexcept
{
    p.started = true;
#ifdef _WIN32
    if (p.attach) {
        HMODULE mod = nullptr;
        if (::GetModuleHandleExW(GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
                                 reinterpret_cast<LPCWSTR>(p.attach), &mod) &&
            mod != nullptr) {
            p.module = mod;
            wchar_t buf[MAX_PATH * 4u]{};
            const DWORD n = ::GetModuleFileNameW(mod, buf, static_cast<DWORD>(std::size(buf)));
            if (n > 0u && n < std::size(buf))
                p.leaf = std::filesystem::path(buf).filename().string();
        }
    }
#else
    Dl_info info{};
    if (p.attach && dladdr(reinterpret_cast<void*>(p.attach), &info) != 0 && info.dli_fbase) {
        p.module = info.dli_fbase;
        p.leaf = info.dli_fname ? std::filesystem::path(info.dli_fname).filename().string() : std::string{};
    }
#endif
    if (p.leaf.empty())
        p.leaf = p.name;
    if (!s.live.load(std::memory_order_acquire) || !p.module) {
        log(VISE_LOG_WARN, "ViceHook plugin '" + p.name + "' not loaded: the ViceHook bridge is not running");
        record(s, p, kErrorDllInitFailed);
        return;
    }
    bool bound = false;
    if (!guarded([&] { bound = p.bind(&dispatch_table()) != 0; }) || !bound) {
        log(VISE_LOG_WARN, "ViceHook plugin '" + p.name + "' refused the ViceHook export table");
        record(s, p, kErrorDllInitFailed);
        return;
    }
    p.attached = attach_plugin(s, p);
    record(s, p, p.attached ? 0u : kErrorDllInitFailed);
    log(p.attached ? VISE_LOG_INFO : VISE_LOG_WARN,
        p.attached ? "VISE started ViceHook plugin: " + p.name
                   : "ViceHook plugin '" + p.name + "' failed in its attach entry");
}

void reload_plugins(State& s) noexcept
{
    std::lock_guard lock(s.plugins_mutex);
    for (auto& p : s.plugins) {
        if (!p->started || !p->module)
            continue;
        unload_plugin(s, *p);
        p->attached = attach_plugin(s, *p);
        record(s, *p, p->attached ? 0u : kErrorDllInitFailed);
        if (!p->attached)
            log(VISE_LOG_WARN, "ViceHook plugin reload failed: " + p->name);
    }
}

void apply_title_blocks() noexcept
{
    const auto* h = pengvin_vise_host();
    if (!h)
        return;
    bool keys[256]{};
    const uint32_t flags = vise::compat::vicehook_port_title_blocks(keys);
    if (h->input.block_title) {
        if (flags & VH_BLOCK_KEYBOARD)
            h->input.block_title(h->input.ctx, PENGVIN_BLOCK_KEYBOARD);
        if (flags & VH_BLOCK_PAD_NAV)
            h->input.block_title(h->input.ctx, PENGVIN_BLOCK_PAD_NAV);
    }
    // VH_BLOCK_MOUSE: clicks and the wheel are eaten report by report in on_mouse, as ViceHook's
    // mouse hook eats them; the pointer still moves.
    if ((flags & VH_BLOCK_KEYBOARD) == 0u && h->input_ext.block_key) {
        for (int vk = 1; vk < 256; ++vk)
            if (keys[vk])
                h->input_ext.block_key(h->input_ext.ctx, static_cast<uint8_t>(vk));
    }
}

} // namespace

void start(const StartInfo& info) noexcept
{
    auto& s = state();
    if (s.live.load(std::memory_order_acquire) || !info.core)
        return;
    try {
        s.core = info.core;
        s.game_ui = info.game_ui;
        s.anim_pose = info.anim_pose;
        const auto* host = pengvin_vise_host();
        std::filesystem::path ini_dir = info.ini_dir;
        if (ini_dir.empty() && host && host->mod_dir.data && host->mod_dir.len)
            ini_dir = std::string(reinterpret_cast<const char*>(host->mod_dir.data), host->mod_dir.len);
        vise::compat::vicehook_port_attach(ini_dir);
        s.session = std::make_unique<vise::offline::Core::Plugin>(*info.core);
        if (s.session->start(&vise_compat_vicehook_init, &vise_compat_vicehook_shutdown) != VISE_OK) {
            s.session.reset();
            log(VISE_LOG_WARN, "ViceHook compatibility bridge did not start");
            return;
        }
        vise_compat_vicehook_set_native_exists(&query_native_exists, &s);

        s.autosave_slot = verified_autosave_slot(host);
        s.layer = launcher_layer();
        s.patterns = std::to_string((info.pins_verified ? 2 : 0) + int(info.methods_verified) +
                                    int(s.autosave_slot != 0u)) +
                     " of 8 engine patterns resolved; not found: script_call, newobj, gc_heap_base, gc_heap_size" +
                     (info.pins_verified ? "" : ", pin, unpin") +
                     (info.methods_verified ? "" : ", scene_methods") +
                     (s.autosave_slot ? "" : ", autosave_job");

        auto& svc = s.services;
        svc = {};
        svc.size = sizeof(svc);
        svc.live_game = 1u;
        svc.ctx = &s;
        svc.layer = {s.layer.data(), s.layer.size()};
        svc.log_path = {}; // VISE on PengVIn writes no vise.log of its own: its log goes to PengVIn's
        svc.patterns = {s.patterns.data(), s.patterns.size()};
        svc.native_count = &svc_native_count;
        svc.wake_reload_worker = &svc_wake_reload_worker;
        svc.mission_flag = &svc_mission_flag;
        svc.hold_saves = &svc_hold_saves;
        svc.drop_saves = &svc_drop_saves;
        svc.autosave_running = &svc_autosave_running;
        svc.set_flow_running = &svc_set_flow_running;
        svc.draw_image = &svc_draw_image;
        svc.get_gameui_api = &svc_get_gameui_api;
        svc.native_watch_tap = &native_watch_tap;
        svc.get_anim_pose_api = &svc_get_anim_pose_api;
        if (info.game_ui && info.game_ui->phone_ready.load(std::memory_order_acquire))
            svc.phone_reminders = &svc_phone_reminders;
        if (info.game_ui && info.game_ui->pause_ready.load(std::memory_order_acquire))
            svc.pause_row_state = &svc_pause_row_state;
        if (info.game_ui && info.game_ui->radio_ready.load(std::memory_order_acquire))
            svc.radio_station_key = &svc_radio_station_key;
        if (vise::core::native_items_info_ready()) {
            svc.item_info_add = &svc_item_info_add;
            svc.item_info_remove = &svc_item_info_remove;
            svc.item_info_has = &svc_item_info_has;
            svc.wardrobe_items = &svc_wardrobe_items;
        }
        if (vise::core::native_store_prices_ready()) {
            svc.item_price_add = &svc_item_price_add;
            svc.item_price_remove = &svc_item_price_remove;
            svc.item_price_has = &svc_item_price_has;
        }
        if (info.pins_verified && info.methods_verified && info.scene_pin && info.scene_target && info.scene_release) {
            svc.scene_pin = info.scene_pin;
            svc.scene_target = info.scene_target;
            svc.scene_release = info.scene_release;
        }
        s.control = {};
        s.control.size = sizeof(s.control);
        if (!vise_compat_vicehook_configure(&svc, &s.control)) {
            vise_compat_vicehook_set_native_exists(nullptr, nullptr);
            s.session->stop();
            s.session.reset();
            s.control = {};
            log(VISE_LOG_WARN, "ViceHook compatibility bridge refused its services");
            return;
        }
        s.live.store(true, std::memory_order_release);
        log(VISE_LOG_INFO, "attached ViceHook compatibility bridge (built in)");
    } catch (...) {
        s.session.reset();
    }
}

void start_pending() noexcept
{
    auto& s = state();
    std::lock_guard lock(s.plugins_mutex);
    for (auto& p : s.plugins)
        if (!p->started)
            start_plugin(s, *p);
}

void after_dispatch() noexcept
{
    auto& s = state();
    if (!s.live.load(std::memory_order_acquire))
        return;
    if (s.reload_requested.exchange(false, std::memory_order_acq_rel) && s.control.take_reload &&
        s.control.take_reload()) {
        if (s.game_ui)
            vise::core::game_ui_clear_phone_reminders(*s.game_ui);
        if (s.core)
            s.core->run_in_script_tick([&] { reload_plugins(s); });
        else
            reload_plugins(s);
        if (s.control.finish_reload)
            s.control.finish_reload();
    }
    unwatch_retired();
    apply_title_blocks();
}

void set_hud_surface(const pengvin_overlay_t* surface) noexcept
{
    tls_hud_surface = surface;
}

bool on_mouse(uint8_t buttons, int32_t wheel) noexcept
{
    if (!state().live.load(std::memory_order_acquire))
        return false;
    return vise::compat::vicehook_port_mouse(buttons, wheel);
}

bool key_blocked(uint8_t vk) noexcept
{
    auto& s = state();
    return s.live.load(std::memory_order_acquire) && s.control.key_blocked && s.control.key_blocked(vk) != 0;
}

void shutdown() noexcept
{
    auto& s = state();
    {
        std::lock_guard lock(s.plugins_mutex);
        for (auto& p : s.plugins) {
            unload_plugin(s, *p);
            if (p->started && p->bind)
                (void)guarded([&] { (void)p->bind(nullptr); });
        }
        s.plugins.clear();
    }
    if (!s.live.exchange(false, std::memory_order_acq_rel))
        return;
    if (const auto* h = PENGVIN_VISE_HOST_WITH(native_watch); h && h->native_watch.unwatch) {
        {
            std::lock_guard lock(s.tap.mutex);
            for (const auto& [id, handle] : s.tap.handles)
                s.tap.retired.push_back(handle);
            s.tap.handles.clear();
            s.tap.post = nullptr;
            s.tap.post_ctx = nullptr;
        }
    }
    unwatch_retired();
    if (s.session) {
        s.session->stop();
        s.session.reset();
    }
    vise_compat_vicehook_set_native_exists(nullptr, nullptr);
    (void)vise_compat_vicehook_configure(nullptr, nullptr);
    s.control = {};
    s.services = {};
    s.core = nullptr;
    s.game_ui = nullptr;
    s.anim_pose = nullptr;
}

bool is_live() noexcept
{
    return state().live.load(std::memory_order_acquire);
}

void record_external_plugin(std::string_view leaf, uint32_t error) noexcept
{
    auto& s = state();
    if (s.live.load(std::memory_order_acquire) && s.control.record_plugin)
        s.control.record_plugin(vise_str_view_t{leaf.data(), leaf.size()}, error);
}

void notify_external_on_load(void (*fn)()) noexcept
{
    auto& s = state();
    if (fn && s.live.load(std::memory_order_acquire) && s.control.on_load)
        s.control.on_load(fn);
}

void notify_external_before_unload(void* module) noexcept
{
    auto& s = state();
    if (module && s.live.load(std::memory_order_acquire) && s.control.before_unload)
        s.control.before_unload(module);
}

} // namespace vise::port::vicehook

extern "C" void pengvin_vise_register_vicehook_plugin(const char* name, const char* dir, uintptr_t bind_ptr,
                                                      uintptr_t attach_ptr, uintptr_t detach_ptr,
                                                      uintptr_t on_load_ptr) noexcept
{
    using namespace vise::port::vicehook;
    if (!name || !*name || bind_ptr == 0u || attach_ptr == 0u)
        return;
    try {
        auto& s = state();
        std::lock_guard lock(s.plugins_mutex);
        for (const auto& p : s.plugins)
            if (p->name == name)
                return;
        auto p = std::make_unique<Plugin>();
        p->name = name;
        p->dir = dir ? dir : "";
        p->bind = reinterpret_cast<vise_vh_bind_fn>(bind_ptr);
        p->attach = reinterpret_cast<vise_vh_module_fn>(attach_ptr);
        p->detach = reinterpret_cast<vise_vh_module_fn>(detach_ptr);
        p->on_load = reinterpret_cast<vise_vh_on_load_entry_fn>(on_load_ptr);
        s.plugins.push_back(std::move(p));
    } catch (...) {
    }
}
