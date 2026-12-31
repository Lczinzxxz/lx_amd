#include <vise/compat/shvi_bridge.hpp>

#include <vise/fault_guard.hpp>
#include <vise/game_call.hpp>
#include <vise/hud_hint.hpp>
#include <vise/native_registry.hpp>
#include <vise/objective_text.hpp>
#include <vise/pattern_scanner.hpp>
#include <vise/ped_spawn.hpp>

#include <algorithm>
#include <array>
#include <cmath>
#include <cstddef>
#include <cstring>
#include <limits>
#include <span>
#include <string_view>

namespace vise::compat {
namespace {

constexpr uint64_t shvi_hash_mask = 0xFFFF000000000000ull;

constexpr uint32_t at_string_hash(std::string_view text) noexcept
{
    uint32_t hash = 0;
    std::size_t idx = 0;
    const bool quoted = !text.empty() && text[0] == '"';
    if (quoted)
        ++idx;
    for (; idx < text.size() && !(quoted && text[idx] == '"'); ++idx) {
        char ch = text[idx];
        if (ch >= 'A' && ch <= 'Z')
            ch = static_cast<char>(ch - 'A' + 'a');
        else if (ch == '\\')
            ch = '/';
        hash += static_cast<uint8_t>(ch);
        hash += (hash << 10u);
        hash ^= (hash >> 6u);
    }
    hash += (hash << 3u);
    hash ^= (hash >> 11u);
    hash += (hash << 15u);
    return hash;
}

constexpr uint64_t make_engine_hash(std::string_view name) noexcept
{
    return SHVI_ENGINE_HASH_TAG | static_cast<uint64_t>(at_string_hash(name));
}

constexpr uint64_t kHashUiDrawRect = make_engine_hash("UI_DRAW_RECT");
constexpr uint64_t kHashUiDrawText = make_engine_hash("UI_DRAW_TEXT");
constexpr uint64_t kHashUiDisableMenuControls = make_engine_hash("UI_DISABLE_MENU_CONTROLS");
constexpr uint64_t kHashStringHash = make_engine_hash("STRING_HASH");

struct NativeStage {
    uint64_t hash = 0;
    uint32_t arg_count = 0;
    std::array<uint64_t, VISE_NATIVE_MAX_ARGS> args{};
    std::array<uint64_t, 16> returns{};
};

thread_local NativeStage g_tls_native_stage{};
thread_local ShviPluginBridge* g_tls_starting_bridge = nullptr;
thread_local ShviPluginBridge* g_tls_active_bridge = nullptr;
thread_local uint32_t g_tls_callback_depth = 0u;
thread_local bool g_tls_in_fiber = false;

std::mutex g_registry_mutex{};
std::vector<ShviPluginBridge*> g_active_bridges{};

struct ActiveScope {
    ShviPluginBridge* prev_bridge = nullptr;
    uint32_t prev_depth = 0u;
    bool prev_fiber = false;

    ActiveScope(ShviPluginBridge* bridge, bool in_callback, bool in_fiber) noexcept
        : prev_bridge(g_tls_active_bridge),
          prev_depth(g_tls_callback_depth),
          prev_fiber(g_tls_in_fiber)
    {
        g_tls_active_bridge = bridge;
        if (in_callback)
            ++g_tls_callback_depth;
        g_tls_in_fiber = in_fiber;
    }

    ~ActiveScope() noexcept
    {
        g_tls_active_bridge = prev_bridge;
        g_tls_callback_depth = prev_depth;
        g_tls_in_fiber = prev_fiber;
    }
};

float bits_to_f32(uint64_t cell) noexcept
{
    const uint32_t raw = static_cast<uint32_t>(cell & 0xFFFFFFFFull);
    float value = 0.0f;
    std::memcpy(&value, &raw, sizeof(value));
    return value;
}

uint32_t f32_to_bits(float value) noexcept
{
    uint32_t raw = 0u;
    std::memcpy(&raw, &value, sizeof(raw));
    return raw;
}

struct GuardedPatternScan {
    const std::byte* base = nullptr;
    std::size_t size = 0u;
    const vise::core::Pattern* pattern = nullptr;
    std::array<std::size_t, 8> offsets{};
    std::size_t total = 0u;
};

void pattern_scan_thunk(void* user)
{
    auto& ctx = *static_cast<GuardedPatternScan*>(user);
    ctx.total = vise::core::scan_all_patterns(
        std::span<const std::byte>(ctx.base, ctx.size), *ctx.pattern, ctx.offsets);
}

struct GuardedGameCall {
    void* fn = nullptr;
    const uint64_t* args = nullptr;
    uint32_t argc = 0u;
    uint64_t result = 0u;
};

// PengVIn port: ctx.fn is game code (Windows x64 ABI). Every cast below names
// VISE_GAME_CALL, which is ms_abi on Linux and empty on Windows, so the
// arguments land in rcx/rdx/r8/r9 + stack as the game expects.
void game_call_thunk(void* user)
{
    auto& ctx = *static_cast<GuardedGameCall*>(user);
    const auto a = [&](uint32_t idx) -> uint64_t {
        return (ctx.args && idx < ctx.argc) ? ctx.args[idx] : 0ull;
    };
    switch (ctx.argc) {
    case 0:
        ctx.result = reinterpret_cast<uint64_t (VISE_GAME_CALL *)()>(ctx.fn)();
        break;
    case 1:
        ctx.result = reinterpret_cast<uint64_t (VISE_GAME_CALL *)(uint64_t)>(ctx.fn)(a(0));
        break;
    case 2:
        ctx.result = reinterpret_cast<uint64_t (VISE_GAME_CALL *)(uint64_t, uint64_t)>(ctx.fn)(a(0), a(1));
        break;
    case 3:
        ctx.result = reinterpret_cast<uint64_t (VISE_GAME_CALL *)(uint64_t, uint64_t, uint64_t)>(ctx.fn)(
            a(0), a(1), a(2));
        break;
    case 4:
        ctx.result = reinterpret_cast<uint64_t (VISE_GAME_CALL *)(uint64_t, uint64_t, uint64_t, uint64_t)>(ctx.fn)(
            a(0), a(1), a(2), a(3));
        break;
    case 5:
        ctx.result = reinterpret_cast<uint64_t (VISE_GAME_CALL *)(uint64_t, uint64_t, uint64_t, uint64_t,
                                                   uint64_t)>(ctx.fn)(
            a(0), a(1), a(2), a(3), a(4));
        break;
    case 6:
        ctx.result = reinterpret_cast<uint64_t (VISE_GAME_CALL *)(uint64_t, uint64_t, uint64_t, uint64_t,
                                                   uint64_t, uint64_t)>(ctx.fn)(
            a(0), a(1), a(2), a(3), a(4), a(5));
        break;
    case 7:
        ctx.result = reinterpret_cast<uint64_t (VISE_GAME_CALL *)(uint64_t, uint64_t, uint64_t, uint64_t,
                                                   uint64_t, uint64_t, uint64_t)>(ctx.fn)(
            a(0), a(1), a(2), a(3), a(4), a(5), a(6));
        break;
    case 8:
        ctx.result = reinterpret_cast<uint64_t (VISE_GAME_CALL *)(uint64_t, uint64_t, uint64_t, uint64_t,
                                                   uint64_t, uint64_t, uint64_t, uint64_t)>(ctx.fn)(
            a(0), a(1), a(2), a(3), a(4), a(5), a(6), a(7));
        break;
    case 9:
        ctx.result = reinterpret_cast<uint64_t (VISE_GAME_CALL *)(uint64_t, uint64_t, uint64_t, uint64_t,
                                                   uint64_t, uint64_t, uint64_t, uint64_t,
                                                   uint64_t)>(ctx.fn)(
            a(0), a(1), a(2), a(3), a(4), a(5), a(6), a(7), a(8));
        break;
    case 10:
        ctx.result = reinterpret_cast<uint64_t (VISE_GAME_CALL *)(uint64_t, uint64_t, uint64_t, uint64_t,
                                                   uint64_t, uint64_t, uint64_t, uint64_t,
                                                   uint64_t, uint64_t)>(ctx.fn)(
            a(0), a(1), a(2), a(3), a(4), a(5), a(6), a(7), a(8), a(9));
        break;
    case 11:
        ctx.result = reinterpret_cast<uint64_t (VISE_GAME_CALL *)(uint64_t, uint64_t, uint64_t, uint64_t,
                                                   uint64_t, uint64_t, uint64_t, uint64_t,
                                                   uint64_t, uint64_t, uint64_t)>(ctx.fn)(
            a(0), a(1), a(2), a(3), a(4), a(5), a(6), a(7), a(8), a(9), a(10));
        break;
    case 12:
        ctx.result = reinterpret_cast<uint64_t (VISE_GAME_CALL *)(uint64_t, uint64_t, uint64_t, uint64_t,
                                                   uint64_t, uint64_t, uint64_t, uint64_t,
                                                   uint64_t, uint64_t, uint64_t, uint64_t)>(ctx.fn)(
            a(0), a(1), a(2), a(3), a(4), a(5), a(6), a(7), a(8), a(9), a(10), a(11));
        break;
    default:
        break;
    }
}

struct GuardedPresentCall {
    shvi_present_fn fn = nullptr;
    const shvi_present_info* info = nullptr;
    void* user = nullptr;
};

void present_call_thunk(void* user)
{
    const auto& ctx = *static_cast<const GuardedPresentCall*>(user);
    ctx.fn(ctx.info, ctx.user);
}

} // namespace

ShviPluginBridge::ShviPluginBridge(vise::offline::Core& core,
                                   std::string plugin_name,
                                   std::filesystem::path plugin_dir,
                                   shvi_plugin_load_fn load_fn,
                                   shvi_plugin_unload_fn unload_fn) noexcept
    : core_(core),
      plugin_name_(std::move(plugin_name)),
      plugin_dir_(std::move(plugin_dir)),
      load_fn_(load_fn),
      unload_fn_(unload_fn)
{
}

ShviPluginBridge::~ShviPluginBridge() noexcept
{
    unregister_global();
}

void ShviPluginBridge::register_global() noexcept
{
    std::scoped_lock lock(g_registry_mutex);
    if (!registered_globally_) {
        try {
            g_active_bridges.push_back(this);
            registered_globally_ = true;
        } catch (...) {
        }
    }
}

void ShviPluginBridge::unregister_global() noexcept
{
    std::scoped_lock lock(g_registry_mutex);
    if (registered_globally_) {
        std::erase(g_active_bridges, this);
        registered_globally_ = false;
    }
}

ShviPluginBridge* ShviPluginBridge::current_bridge() noexcept
{
    if (g_tls_active_bridge)
        return g_tls_active_bridge;
    std::scoped_lock lock(g_registry_mutex);
    return g_active_bridges.empty() ? nullptr : g_active_bridges.back();
}

const shvi_api& ShviPluginBridge::api_table() noexcept
{
    static const shvi_api table = {
        static_cast<uint32_t>(sizeof(shvi_api)),
        SHVI_ABI_MAJOR,
        SHVI_ABI_MINOR,
        &ShviPluginBridge::api_log,
        &ShviPluginBridge::api_game_name,
        &ShviPluginBridge::api_game_build,
        &ShviPluginBridge::api_is_blocked,
        &ShviPluginBridge::api_script_register,
        &ShviPluginBridge::api_module_unregister,
        &ShviPluginBridge::api_script_wait,
        &ShviPluginBridge::api_native_init,
        &ShviPluginBridge::api_native_push64,
        &ShviPluginBridge::api_native_call,
        &ShviPluginBridge::api_global_ptr,
        &ShviPluginBridge::api_keyboard_register,
        &ShviPluginBridge::api_tick_register,
        &ShviPluginBridge::api_world_get_all,
        &ShviPluginBridge::api_entity_ptr,
        &ShviPluginBridge::api_static_ptr,
        &ShviPluginBridge::api_present_register,
        &ShviPluginBridge::api_present_unregister,
        &ShviPluginBridge::api_native_exists,
        &ShviPluginBridge::api_script_function_call,
        &ShviPluginBridge::api_script_object_pin,
        &ShviPluginBridge::api_script_object_unpin,
        &ShviPluginBridge::api_hud_subtitle_show,
        &ShviPluginBridge::api_hud_subtitle_clear,
        &ShviPluginBridge::api_hud_help_show,
        &ShviPluginBridge::api_hud_help_clear,
        &ShviPluginBridge::api_script_context_enter,
        &ShviPluginBridge::api_script_context_leave,
        &ShviPluginBridge::api_script_native_task,
        &ShviPluginBridge::api_script_task_is_completed,
        &ShviPluginBridge::api_script_owner_tick,
        &ShviPluginBridge::api_input_block,
        &ShviPluginBridge::api_notify,
        &ShviPluginBridge::api_texture_load,
        &ShviPluginBridge::api_draw_image,
        &ShviPluginBridge::api_ped_create,
        &ShviPluginBridge::api_game_image,
        &ShviPluginBridge::api_game_find,
        &ShviPluginBridge::api_game_call,
        &ShviPluginBridge::api_game_hook,
        &ShviPluginBridge::api_game_unhook,
    };
    return table;
}

vise_status_t ShviPluginBridge::start(vise::offline::Core::Plugin& session) noexcept
{
    if (!load_fn_)
        return VISE_ERR_INVALID_ARG;
    ShviPluginBridge* prev = g_tls_starting_bridge;
    g_tls_starting_bridge = this;
    const vise_status_t status =
        session.start(&ShviPluginBridge::vise_entry_shim, &ShviPluginBridge::vise_shutdown_shim);
    g_tls_starting_bridge = prev;
    return status;
}

vise_status_t VISE_CALL ShviPluginBridge::vise_entry_shim(const vise_host_api_v1* host,
                                                          vise_plugin_info_v1* info) noexcept
{
    auto* self = g_tls_starting_bridge;
    if (!self || !host || !info || !vise_host_compatible(host))
        return VISE_ERR_ABI_MISMATCH;

    static constexpr char kVersion[] = "shvi-compat-1.14";
    static constexpr char kAuthor[] = "VISE ScriptHook-VI Bridge";

    info->size = sizeof(vise_plugin_info_v1);
    info->abi_major = VISE_ABI_MAJOR;
    info->abi_minor = VISE_ABI_MINOR;
    info->name = {self->plugin_name_.data(), self->plugin_name_.size()};
    info->version = {kVersion, sizeof(kVersion) - 1u};
    info->author = {kAuthor, sizeof(kAuthor) - 1u};

    self->host_ = host;
    self->register_global();

    (void)host->register_tick(host->ctx, &ShviPluginBridge::housekeeping_tick, self,
                              &self->housekeeping_tick_);
    if (host->register_hud) {
        (void)host->register_hud(host->ctx, &ShviPluginBridge::hud_draw_thunk, self,
                                 &self->hud_handle_);
    }

    int rc = SHVI_E_FAILED;
    {
        ActiveScope scope(self, false, false);
        rc = self->load_fn_(&api_table());
    }
    if (rc != SHVI_OK) {
        self->unregister_global();
        self->host_ = nullptr;
        return rc == SHVI_E_ABI_MISMATCH ? VISE_ERR_ABI_MISMATCH : VISE_ERR_INTERNAL;
    }
    return VISE_OK;
}

void VISE_CALL ShviPluginBridge::vise_shutdown_shim(const vise_host_api_v1* host) noexcept
{
    ShviPluginBridge* self = nullptr;
    {
        std::scoped_lock lock(g_registry_mutex);
        for (auto* candidate : g_active_bridges) {
            if (candidate && candidate->host_ == host) {
                self = candidate;
                break;
            }
        }
    }
    if (!self)
        return;

    if (self->unload_fn_) {
        ActiveScope scope(self, false, false);
        self->unload_fn_();
    }

    {
        std::scoped_lock lock(self->state_mutex_);
        self->scripts_.clear();
        self->ticks_.clear();
        self->keys_.clear();
        self->presents_.clear();
    }
    self->overlay_.clear_all();
    self->input_block_flags_.store(0u, std::memory_order_release);
    self->unregister_global();
    self->host_ = nullptr;
}

void VISE_CALL ShviPluginBridge::housekeeping_tick(void* user, double /*dt_seconds*/) noexcept
{
    auto* self = static_cast<ShviPluginBridge*>(user);
    if (!self)
        return;
    self->overlay_.commit_frame();
    self->input_block_flags_.store(0u, std::memory_order_release);
}

void VISE_CALL ShviPluginBridge::hud_draw_thunk(void* user, const vise_draw_api_v1* draw) noexcept
{
    auto* self = static_cast<ShviPluginBridge*>(user);
    if (!self)
        return;
    self->overlay_.render(draw);
}

void VISE_CALL ShviPluginBridge::script_trampoline(void* user) noexcept
{
    auto* entry = static_cast<ScriptEntry*>(user);
    if (!entry || !entry->bridge || !entry->fn)
        return;
    ActiveScope scope(entry->bridge, true, true);
    entry->fn(entry->user);
}

void VISE_CALL ShviPluginBridge::tick_trampoline(void* user, double /*dt_seconds*/) noexcept
{
    auto* entry = static_cast<TickEntry*>(user);
    if (!entry || !entry->bridge || !entry->fn)
        return;
    ActiveScope scope(entry->bridge, true, false);
    entry->fn(entry->user);
}

void VISE_CALL ShviPluginBridge::key_trampoline(void* user, uint32_t vk_code, int32_t down,
                                                uint32_t /*modifiers*/) noexcept
{
    auto* entry = static_cast<KeyEntry*>(user);
    if (!entry || !entry->bridge || !entry->fn)
        return;
    ActiveScope scope(entry->bridge, false, false);
    entry->fn(vk_code, down ? 1 : 0, entry->user);
}

uint64_t ShviPluginBridge::resolve_shvi_hash(uint64_t hash) const noexcept
{
    if (hash == 0u)
        return 0u;
    if ((hash & shvi_hash_mask) == SHVI_ENGINE_HASH_TAG) {
        const auto* registry = core_.native_registry();
        if (registry) {
            const uint32_t name_hash = static_cast<uint32_t>(hash & 0xFFFFFFFFull);
            if (const auto resolved = registry->find_hash_by_joaat(name_hash); resolved.has_value())
                return *resolved;
        }
    }
    return hash;
}

bool ShviPluginBridge::has_shvi_hash(uint64_t hash) const noexcept
{
    if (hash == 0u)
        return false;
    if (hash == kHashUiDrawRect || hash == kHashUiDrawText ||
        hash == kHashUiDisableMenuControls || hash == kHashStringHash) {
        return true;
    }
    const auto* registry = core_.native_registry();
    if (!registry)
        return false;
    const uint64_t resolved = resolve_shvi_hash(hash);
    return registry->contains(resolved);
}

void ShviPluginBridge::unregister_all_for_module(void* module) noexcept
{
    if (!module || !host_)
        return;
    std::vector<vise_handle_t> script_handles;
    std::vector<vise_handle_t> tick_handles;
    std::vector<vise_handle_t> key_handles;
    {
        std::scoped_lock lock(state_mutex_);
        for (auto it = scripts_.begin(); it != scripts_.end();) {
            if ((*it)->module == module) {
                script_handles.push_back((*it)->handle);
                it = scripts_.erase(it);
            } else {
                ++it;
            }
        }
        for (auto it = ticks_.begin(); it != ticks_.end();) {
            if ((*it)->module == module) {
                tick_handles.push_back((*it)->handle);
                it = ticks_.erase(it);
            } else {
                ++it;
            }
        }
        if (scripts_.empty() && ticks_.empty()) {
            for (const auto& key : keys_)
                key_handles.push_back(key->handle);
            keys_.clear();
            presents_.clear();
        }
    }
    for (const auto handle : script_handles) {
        if (host_->unregister_script && vise_handle_valid(handle))
            (void)host_->unregister_script(host_->ctx, handle);
    }
    for (const auto handle : tick_handles) {
        if (host_->unregister_tick && vise_handle_valid(handle))
            (void)host_->unregister_tick(host_->ctx, handle);
    }
    for (const auto handle : key_handles) {
        if (host_->unregister_key && vise_handle_valid(handle))
            (void)host_->unregister_key(host_->ctx, handle);
    }
    overlay_.unregister_module_textures(module);
}

void ShviPluginBridge::dispatch_present(const shvi_present_info& info) noexcept
{
    std::vector<PresentEntry> snapshot;
    {
        std::scoped_lock lock(state_mutex_);
        snapshot = presents_;
    }
    for (const auto& entry : snapshot) {
        if (!entry.fn)
            continue;
        ActiveScope scope(this, false, false);
        GuardedPresentCall call{entry.fn, &info, entry.user};
        const auto report = vise::core::invoke_guarded(&present_call_thunk, &call);
        if (report.faulted) {
            std::scoped_lock lock(state_mutex_);
            std::erase_if(presents_, [&](const PresentEntry& candidate) {
                return candidate.fn == entry.fn && candidate.user == entry.user;
            });
            core_.log(VISE_LOG_ERROR, "shvi present callback faulted and was unregistered");
        }
    }
}

uint32_t ShviPluginBridge::active_input_block_flags() const noexcept
{
    return input_block_flags_.load(std::memory_order_acquire);
}

CompatOverlayState::Stats ShviPluginBridge::overlay_stats() const noexcept
{
    return overlay_.stats();
}

std::vector<CompatOverlayState::DrawCommand> ShviPluginBridge::overlay_commands() const
{
    return overlay_.snapshot_commands();
}

std::size_t ShviPluginBridge::registered_present_count() const noexcept
{
    std::scoped_lock lock(state_mutex_);
    return presents_.size();
}

// --- shvi_api C ABI implementations ---

void ShviPluginBridge::api_log(const char* message) noexcept
{
    auto* self = current_bridge();
    if (!self || !self->host_ || !self->host_->log || !message)
        return;
    const vise_str_view_t view{message, std::strlen(message)};
    self->host_->log(self->host_->ctx, VISE_LOG_INFO, view);
}

const char* ShviPluginBridge::api_game_name() noexcept
{
    return "gta6";
}

uint32_t ShviPluginBridge::api_game_build() noexcept
{
    auto* self = current_bridge();
    if (!self || !self->host_ || !self->host_->target_image)
        return 0u;
    vise_target_image_info_v1 info{};
    info.size = sizeof(info);
    if (self->host_->target_image(self->host_->ctx, &info) != VISE_OK)
        return 0u;
    return info.coff_timestamp;
}

int ShviPluginBridge::api_is_blocked() noexcept
{
    return 0;
}

int ShviPluginBridge::api_script_register(void* module, shvi_script_fn fn, void* user) noexcept
{
    auto* self = current_bridge();
    if (!self || !self->host_ || !self->host_->register_script)
        return SHVI_E_NOT_READY;
    if (!module || !fn)
        return SHVI_E_INVALID_ARG;

    auto entry = std::make_unique<ScriptEntry>();
    entry->module = module;
    entry->bridge = self;
    entry->fn = fn;
    entry->user = user;

    vise_handle_t handle{};
    const vise_status_t status =
        self->host_->register_script(self->host_->ctx, &ShviPluginBridge::script_trampoline,
                                     entry.get(), &handle);
    if (status != VISE_OK)
        return status == VISE_ERR_NOT_SUPPORTED ? SHVI_E_UNSUPPORTED : SHVI_E_FAILED;
    entry->handle = handle;

    std::scoped_lock lock(self->state_mutex_);
    self->scripts_.push_back(std::move(entry));
    return SHVI_OK;
}

void ShviPluginBridge::api_module_unregister(void* module) noexcept
{
    auto* self = current_bridge();
    if (!self || !module)
        return;
    self->unregister_all_for_module(module);
}

void ShviPluginBridge::api_script_wait(uint32_t ms) noexcept
{
    auto* self = current_bridge();
    if (!self || !self->host_ || !self->host_->script_wait)
        return;
    const bool saved_fiber = g_tls_in_fiber;
    const uint32_t saved_depth = g_tls_callback_depth;

    if (ms == 0u) {
        (void)self->host_->script_wait(self->host_->ctx, 0.0);
    } else {
        uint32_t remaining = ms;
        while (remaining > 0u) {
            const uint32_t slice = remaining > 60000u ? 60000u : remaining;
            if (self->host_->script_wait(self->host_->ctx, static_cast<double>(slice)) != VISE_OK)
                break;
            remaining -= slice;
        }
    }

    // Restore thread-local bridge identity after fiber resume.
    g_tls_active_bridge = self;
    g_tls_callback_depth = saved_depth;
    g_tls_in_fiber = saved_fiber;
}

void ShviPluginBridge::api_native_init(uint64_t hash) noexcept
{
    g_tls_native_stage.hash = hash;
    g_tls_native_stage.arg_count = 0u;
    g_tls_native_stage.returns.fill(0u);
}

void ShviPluginBridge::api_native_push64(uint64_t value) noexcept
{
    if (g_tls_native_stage.arg_count < VISE_NATIVE_MAX_ARGS)
        g_tls_native_stage.args[g_tls_native_stage.arg_count++] = value;
}

uint64_t* ShviPluginBridge::api_native_call() noexcept
{
    g_tls_native_stage.returns.fill(0u);
    auto* self = current_bridge();
    if (!self || g_tls_native_stage.hash == 0u)
        return g_tls_native_stage.returns.data();

    const uint64_t raw_hash = g_tls_native_stage.hash;

    // Synthetic VI overlay drawing natives defined by the SHVI SDK contract.
    if (raw_hash == kHashUiDrawRect && g_tls_native_stage.arg_count >= 5u) {
        const float x = bits_to_f32(g_tls_native_stage.args[0]);
        const float y = bits_to_f32(g_tls_native_stage.args[1]);
        const float w = bits_to_f32(g_tls_native_stage.args[2]);
        const float h = bits_to_f32(g_tls_native_stage.args[3]);
        const uint32_t rgba = static_cast<uint32_t>(g_tls_native_stage.args[4] & 0xFFFFFFFFull);
        self->overlay_.add_rect(x, y, w, h, rgba);
        return g_tls_native_stage.returns.data();
    }
    if (raw_hash == kHashUiDrawText && g_tls_native_stage.arg_count >= 7u) {
        const auto* utf8 = reinterpret_cast<const char*>(
            static_cast<uintptr_t>(g_tls_native_stage.args[0]));
        const float x = bits_to_f32(g_tls_native_stage.args[1]);
        const float y = bits_to_f32(g_tls_native_stage.args[2]);
        const float scale = bits_to_f32(g_tls_native_stage.args[3]);
        const uint32_t rgba = static_cast<uint32_t>(g_tls_native_stage.args[5] & 0xFFFFFFFFull);
        const int32_t align = static_cast<int32_t>(g_tls_native_stage.args[6] & 0xFFFFFFFFull);
        if (utf8)
            self->overlay_.add_text(utf8, x, y, scale, rgba, align);
        return g_tls_native_stage.returns.data();
    }
    if (raw_hash == kHashUiDisableMenuControls) {
        (void)api_input_block(SHVI_INPUT_BLOCK_KEYBOARD | SHVI_INPUT_BLOCK_PAD_NAV);
        return g_tls_native_stage.returns.data();
    }

    const uint64_t resolved_hash = self->resolve_shvi_hash(raw_hash);

    if (self->host_ && self->host_->invoke_native) {
        vise_native_ctx_v1 call{};
        call.size = sizeof(call);
        call.arg_count = g_tls_native_stage.arg_count;
        for (uint32_t i = 0; i < call.arg_count; ++i)
            call.args[i] = g_tls_native_stage.args[i];
        const vise_status_t st = self->host_->invoke_native(self->host_->ctx, resolved_hash, &call);
        if (st == VISE_OK) {
            const uint32_t count = std::min<uint32_t>(call.return_count, VISE_NATIVE_MAX_RETURNS);
            for (uint32_t i = 0; i < count; ++i)
                g_tls_native_stage.returns[i] = call.returns[i];
            return g_tls_native_stage.returns.data();
        }
    }

    // Pure offline fallback for STRING_HASH when not bound in a game image.
    if (raw_hash == kHashStringHash && g_tls_native_stage.arg_count >= 1u) {
        const auto* str = reinterpret_cast<const char*>(
            static_cast<uintptr_t>(g_tls_native_stage.args[0]));
        g_tls_native_stage.returns[0] = str ? static_cast<uint64_t>(at_string_hash(str)) : 0ull;
    }

    return g_tls_native_stage.returns.data();
}

uint64_t* ShviPluginBridge::api_global_ptr(int32_t /*index*/) noexcept
{
    return nullptr;
}

int ShviPluginBridge::api_keyboard_register(shvi_keyboard_fn fn, void* user) noexcept
{
    auto* self = current_bridge();
    if (!self || !self->host_ || !self->host_->register_key)
        return SHVI_E_NOT_READY;
    if (!fn)
        return SHVI_E_INVALID_ARG;

    auto entry = std::make_unique<KeyEntry>();
    entry->bridge = self;
    entry->fn = fn;
    entry->user = user;

    vise_handle_t handle{};
    const vise_status_t status =
        self->host_->register_key(self->host_->ctx, &ShviPluginBridge::key_trampoline,
                                  entry.get(), &handle);
    if (status != VISE_OK)
        return status == VISE_ERR_NOT_SUPPORTED ? SHVI_E_UNSUPPORTED : SHVI_E_FAILED;
    entry->handle = handle;

    std::scoped_lock lock(self->state_mutex_);
    self->keys_.push_back(std::move(entry));
    return SHVI_OK;
}

int ShviPluginBridge::api_tick_register(void* module, shvi_tick_fn fn, void* user) noexcept
{
    auto* self = current_bridge();
    if (!self || !self->host_ || !self->host_->register_tick)
        return SHVI_E_NOT_READY;
    if (!module || !fn)
        return SHVI_E_INVALID_ARG;

    auto entry = std::make_unique<TickEntry>();
    entry->module = module;
    entry->bridge = self;
    entry->fn = fn;
    entry->user = user;

    vise_handle_t handle{};
    const vise_status_t status =
        self->host_->register_tick(self->host_->ctx, &ShviPluginBridge::tick_trampoline,
                                   entry.get(), &handle);
    if (status != VISE_OK)
        return status == VISE_ERR_NOT_SUPPORTED ? SHVI_E_UNSUPPORTED : SHVI_E_FAILED;
    entry->handle = handle;

    std::scoped_lock lock(self->state_mutex_);
    self->ticks_.push_back(std::move(entry));
    return SHVI_OK;
}

int ShviPluginBridge::api_world_get_all(uint32_t /*kind*/, shvi_entity_ref* /*out*/,
                                        int /*max*/) noexcept
{
    return SHVI_E_UNSUPPORTED;
}

void* ShviPluginBridge::api_entity_ptr(const shvi_entity_ref* /*ref*/) noexcept
{
    return nullptr;
}

void* ShviPluginBridge::api_static_ptr(uint32_t /*program_hash*/, uint32_t /*module_hash*/,
                                       uint32_t /*field*/) noexcept
{
    return nullptr;
}

int ShviPluginBridge::api_present_register(shvi_present_fn fn, void* user) noexcept
{
    auto* self = current_bridge();
    if (!self)
        return SHVI_E_NOT_READY;
    if (!fn)
        return SHVI_E_INVALID_ARG;

    std::scoped_lock lock(self->state_mutex_);
    for (const auto& existing : self->presents_) {
        if (existing.fn == fn && existing.user == user)
            return SHVI_E_INVALID_ARG;
    }
    try {
        self->presents_.push_back(PresentEntry{fn, user});
        return SHVI_OK;
    } catch (...) {
        return SHVI_E_FAILED;
    }
}

int ShviPluginBridge::api_present_unregister(shvi_present_fn fn, void* user) noexcept
{
    auto* self = current_bridge();
    if (!self)
        return SHVI_E_NOT_READY;
    if (!fn)
        return SHVI_E_INVALID_ARG;

    std::scoped_lock lock(self->state_mutex_);
    const auto count = std::erase_if(self->presents_, [&](const PresentEntry& entry) {
        return entry.fn == fn && entry.user == user;
    });
    return count > 0u ? SHVI_OK : SHVI_E_INVALID_ARG;
}

int ShviPluginBridge::api_native_exists(uint64_t hash) noexcept
{
    auto* self = current_bridge();
    if (!self)
        return 0;
    return self->has_shvi_hash(hash) ? 1 : 0;
}

int ShviPluginBridge::api_script_function_call(uint32_t /*program_hash*/, uint32_t /*code_offset*/,
                                               const uint64_t* /*args*/, uint32_t /*argc*/,
                                               uint64_t* /*ret*/, uint32_t /*retc*/) noexcept
{
    return SHVI_E_UNSUPPORTED;
}

int ShviPluginBridge::api_script_object_pin(uint64_t /*object*/, uint64_t* pin) noexcept
{
    if (pin)
        *pin = 0u;
    return SHVI_E_UNSUPPORTED;
}

int ShviPluginBridge::api_script_object_unpin(uint64_t /*pin*/) noexcept
{
    return SHVI_E_UNSUPPORTED;
}

int ShviPluginBridge::api_hud_subtitle_show(const char* text, int32_t duration_ms) noexcept
{
    auto* self = current_bridge();
    if (!self || !self->host_ || !self->host_->invoke_native)
        return SHVI_E_UNSUPPORTED;
    if (!text)
        return SHVI_E_INVALID_ARG;
    const std::size_t len = std::strlen(text);
    if (len > 511u)
        return SHVI_E_INVALID_ARG;
    if (g_tls_callback_depth == 0u)
        return SHVI_E_NOT_READY;
    const auto* registry = self->core_.native_registry();
    if (!registry || !registry->contains(vise::core::objective_show_native_hash))
        return SHVI_E_UNSUPPORTED;

    const int32_t clamped_ms =
        duration_ms < 0 ? vise::core::objective_max_ms
                        : std::clamp<int32_t>(duration_ms, 0, vise::core::objective_max_ms);
    vise_native_ctx_v1 call{};
    call.size = sizeof(call);
    call.arg_count = 2u;
    call.args[0] = static_cast<uint64_t>(reinterpret_cast<uintptr_t>(text));
    call.args[1] = static_cast<uint64_t>(static_cast<uint32_t>(clamped_ms));
    const vise_status_t st =
        self->host_->invoke_native(self->host_->ctx, vise::core::objective_show_native_hash, &call);
    return st == VISE_OK ? SHVI_OK : SHVI_E_FAILED;
}

int ShviPluginBridge::api_hud_subtitle_clear() noexcept
{
    auto* self = current_bridge();
    if (!self || !self->host_ || !self->host_->invoke_native)
        return SHVI_E_UNSUPPORTED;
    if (g_tls_callback_depth == 0u)
        return SHVI_E_NOT_READY;
    const auto* registry = self->core_.native_registry();
    if (!registry || !registry->contains(vise::core::objective_clear_native_hash))
        return SHVI_E_UNSUPPORTED;

    vise_native_ctx_v1 call{};
    call.size = sizeof(call);
    call.arg_count = 1u;
    call.args[0] = 0u;
    const vise_status_t st =
        self->host_->invoke_native(self->host_->ctx, vise::core::objective_clear_native_hash, &call);
    return st == VISE_OK ? SHVI_OK : SHVI_E_FAILED;
}

int ShviPluginBridge::api_hud_help_show(const char* text, int32_t duration_ms,
                                        uint64_t* id) noexcept
{
    if (id)
        *id = 0u;
    auto* self = current_bridge();
    if (!self || !self->host_ || !self->host_->invoke_native)
        return SHVI_E_UNSUPPORTED;
    if (!text || std::strlen(text) > 511u)
        return SHVI_E_INVALID_ARG;
    if (g_tls_callback_depth == 0u)
        return SHVI_E_NOT_READY;
    const auto* registry = self->core_.native_registry();
    if (!registry || !registry->contains(vise::core::hud_hint_native_hash))
        return SHVI_E_UNSUPPORTED;

    const float seconds = duration_ms < 0
                              ? 0.0f
                              : std::clamp(static_cast<float>(duration_ms) / 1000.0f, 0.1f,
                                           vise::core::hud_hint_max_seconds);
    static constexpr char empty_title[] = "";
    vise_native_ctx_v1 call{};
    call.size = sizeof(call);
    call.arg_count = vise::core::hud_hint_native_args;
    call.args[0] = static_cast<uint64_t>(reinterpret_cast<uintptr_t>(empty_title));
    call.args[1] = static_cast<uint64_t>(reinterpret_cast<uintptr_t>(text));
    call.args[2] = static_cast<uint64_t>(f32_to_bits(seconds));
    const vise_status_t st =
        self->host_->invoke_native(self->host_->ctx, vise::core::hud_hint_native_hash, &call);
    if (st != VISE_OK)
        return SHVI_E_FAILED;
    if (id)
        *id = call.returns[0];
    return SHVI_OK;
}

int ShviPluginBridge::api_hud_help_clear(uint64_t id) noexcept
{
    auto* self = current_bridge();
    if (!self || !self->host_ || !self->host_->invoke_native)
        return SHVI_E_UNSUPPORTED;
    if (g_tls_callback_depth == 0u)
        return SHVI_E_NOT_READY;
    const auto* registry = self->core_.native_registry();
    if (!registry)
        return SHVI_E_UNSUPPORTED;
    const auto clear_hash = registry->find_hash_by_joaat(at_string_hash("_CLEAR_MESSAGE_REQUEST"));
    if (!clear_hash.has_value())
        return SHVI_E_UNSUPPORTED;

    vise_native_ctx_v1 call{};
    call.size = sizeof(call);
    call.arg_count = 2u;
    call.args[0] = vise::core::hud_hint_message_type;
    call.args[1] = id;
    const vise_status_t st = self->host_->invoke_native(self->host_->ctx, *clear_hash, &call);
    return st == VISE_OK ? SHVI_OK : SHVI_E_FAILED;
}

int ShviPluginBridge::api_script_context_enter(uint32_t /*program*/) noexcept
{
    return SHVI_E_UNSUPPORTED;
}

int ShviPluginBridge::api_script_context_leave() noexcept
{
    return SHVI_E_UNSUPPORTED;
}

int ShviPluginBridge::api_script_native_task(uint64_t /*native*/, uint64_t /*task_type*/,
                                             const uint64_t* /*args*/, uint32_t /*argc*/,
                                             uint64_t* task) noexcept
{
    if (task)
        *task = 0u;
    return SHVI_E_UNSUPPORTED;
}

int ShviPluginBridge::api_script_task_is_completed(uint64_t /*task*/, int32_t* done) noexcept
{
    if (done)
        *done = 0;
    return SHVI_E_UNSUPPORTED;
}

int ShviPluginBridge::api_script_owner_tick() noexcept
{
    return g_tls_callback_depth > 0u ? SHVI_OK : SHVI_E_NOT_READY;
}

int ShviPluginBridge::api_input_block(uint32_t flags) noexcept
{
    auto* self = current_bridge();
    if (!self)
        return SHVI_E_NOT_READY;
    const uint32_t mask = SHVI_INPUT_BLOCK_KEYBOARD | SHVI_INPUT_BLOCK_PAD_NAV;
    if ((flags & ~mask) != 0u)
        return SHVI_E_INVALID_ARG;
    self->input_block_flags_.fetch_or(flags, std::memory_order_acq_rel);
    return SHVI_OK;
}

int ShviPluginBridge::api_notify(const char* utf8, int32_t duration_ms) noexcept
{
    auto* self = current_bridge();
    if (!self)
        return SHVI_E_NOT_READY;
    if (!utf8 || utf8[0] == '\0')
        return SHVI_E_INVALID_ARG;
    self->overlay_.push_notification(utf8, duration_ms);
    if (self->host_ && self->host_->log) {
        const std::string line = std::string("[SHVI notify] ") + utf8;
        self->host_->log(self->host_->ctx, VISE_LOG_INFO, {line.data(), line.size()});
    }
    return SHVI_OK;
}

int ShviPluginBridge::api_texture_load(void* module, const char* utf8_path, uint32_t* id) noexcept
{
    if (id)
        *id = 0u;
    auto* self = current_bridge();
    if (!self)
        return SHVI_E_NOT_READY;
    if (!module || !utf8_path || !id)
        return SHVI_E_INVALID_ARG;
    const uint32_t tex_id = self->overlay_.register_texture(module, self->plugin_dir_, utf8_path);
    if (tex_id == 0u)
        return SHVI_E_FAILED;
    *id = tex_id;
    return SHVI_OK;
}

int ShviPluginBridge::api_draw_image(uint32_t id, float x, float y, float w, float h,
                                     uint32_t rgba) noexcept
{
    auto* self = current_bridge();
    if (!self)
        return SHVI_E_NOT_READY;
    if (g_tls_callback_depth == 0u)
        return SHVI_E_NOT_READY;
    return self->overlay_.add_image(id, x, y, w, h, rgba) ? SHVI_OK : SHVI_E_INVALID_ARG;
}

int ShviPluginBridge::api_ped_create(uint64_t model, float x, float y, float z, float heading,
                                     uint32_t /*timeout_ms*/, shvi_entity_ref* out) noexcept
{
    if (out)
        *out = {0u, 0u};
    auto* self = current_bridge();
    if (!self || !self->host_ || !self->host_->invoke_native)
        return SHVI_E_UNSUPPORTED;
    if (!out || model == 0u || !std::isfinite(x) || !std::isfinite(y) || !std::isfinite(z) ||
        !std::isfinite(heading)) {
        return SHVI_E_INVALID_ARG;
    }
    if (!g_tls_in_fiber)
        return SHVI_E_NOT_READY;
    const auto* registry = self->core_.native_registry();
    if (!registry || !registry->contains(vise::core::ped_spawn_native_hash))
        return SHVI_E_UNSUPPORTED;

    vise_native_ctx_v1 call{};
    call.size = sizeof(call);
    call.arg_count = vise::core::ped_spawn_native_args;
    call.args[0] = model;
    call.args[1] = static_cast<uint64_t>(f32_to_bits(x)) |
                   (static_cast<uint64_t>(f32_to_bits(y)) << 32u);
    call.args[2] = static_cast<uint64_t>(f32_to_bits(z));
    call.args[3] = static_cast<uint64_t>(f32_to_bits(heading));
    const vise_status_t st =
        self->host_->invoke_native(self->host_->ctx, vise::core::ped_spawn_native_hash, &call);
    if (st != VISE_OK || call.returns[0] == 0u)
        return SHVI_E_FAILED;
    if (call.return_count >= 2u) {
        out->lo = call.returns[0];
        out->hi = call.returns[1];
    }
    return SHVI_OK;
}

void* ShviPluginBridge::api_game_image(size_t* size) noexcept
{
    if (size)
        *size = 0u;
    auto* self = current_bridge();
    if (!self || !self->host_ || !self->host_->target_image)
        return nullptr;
    vise_target_image_info_v1 info{};
    info.size = sizeof(info);
    if (self->host_->target_image(self->host_->ctx, &info) != VISE_OK || info.base_address == 0u ||
        info.image_size == 0u) {
        return nullptr;
    }
    if (size)
        *size = static_cast<size_t>(info.image_size);
    return reinterpret_cast<void*>(static_cast<uintptr_t>(info.base_address));
}

void* ShviPluginBridge::api_game_find(const char* pattern, uint32_t* matches) noexcept
{
    if (matches)
        *matches = 0u;
    if (!pattern)
        return nullptr;

    size_t img_size = 0u;
    void* base = api_game_image(&img_size);
    if (!base || img_size == 0u)
        return nullptr;

    const auto parsed = vise::core::parse_pattern(pattern);
    if (parsed.error != vise::core::PatternError::none || parsed.pattern.length == 0u)
        return nullptr;
    // SHVI contract requires the first and last bytes to be concrete (non-wildcard).
    if (parsed.pattern.bytes[0].wildcard ||
        parsed.pattern.bytes[parsed.pattern.length - 1u].wildcard) {
        return nullptr;
    }

    GuardedPatternScan scan{};
    scan.base = static_cast<const std::byte*>(base);
    scan.size = img_size;
    scan.pattern = &parsed.pattern;
    const auto report = vise::core::invoke_guarded(&pattern_scan_thunk, &scan);
    if (report.faulted)
        return nullptr;

    const uint32_t clamped = static_cast<uint32_t>(std::min<std::size_t>(scan.total, 8u));
    if (matches)
        *matches = clamped;
    if (scan.total != 1u)
        return nullptr;
    return static_cast<uint8_t*>(base) + scan.offsets[0];
}

int ShviPluginBridge::api_game_call(void* function, uint32_t flags, const uint64_t* args,
                                    uint32_t argc, uint64_t* ret) noexcept
{
    if (ret)
        *ret = 0u;
    if (!function || argc > SHVI_CALL_MAX_ARGS || (argc > 0u && !args))
        return SHVI_E_INVALID_ARG;
    if (flags == SHVI_CALL_SCRIPT_HEAP)
        return SHVI_E_UNSUPPORTED;
    if (flags != 0u)
        return SHVI_E_INVALID_ARG;
    if (g_tls_callback_depth == 0u)
        return SHVI_E_NOT_READY;

    GuardedGameCall call{function, args, argc, 0u};
    const auto report = vise::core::invoke_guarded(&game_call_thunk, &call);
    if (report.faulted)
        return SHVI_E_FAILED;
    if (ret)
        *ret = call.result;
    return SHVI_OK;
}

int ShviPluginBridge::api_game_hook(void* /*module*/, void* /*target*/, void* /*detour*/,
                                    void** original) noexcept
{
    if (original)
        *original = nullptr;
    return SHVI_E_UNSUPPORTED;
}

int ShviPluginBridge::api_game_unhook(void* /*target*/) noexcept
{
    return SHVI_E_UNSUPPORTED;
}

} // namespace vise::compat
