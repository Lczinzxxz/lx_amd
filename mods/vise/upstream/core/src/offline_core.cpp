#include <vise/offline_core.hpp>

#include <algorithm>
#include <array>
#include <chrono>
#include <cmath>
#include <cstddef>
#include <cstdint>
#include <cstdio>
#include <cstring>
#include <limits>
#include <string>
#include <string_view>
#include <utility>

namespace vise::offline {

namespace {

void log_fault_message(Core::LogSink sink, void* log_context, std::string_view prefix,
                       const vise::core::FaultReport& report) noexcept
{
    if (!sink)
        return;

    try {
        const std::string formatted = vise::core::format_fault_report(report);
        std::string message;
        message.reserve(prefix.size() + formatted.size());
        message.append(prefix);
        message.append(formatted);
        sink(log_context, VISE_LOG_ERROR, {message.data(), message.size()});
        return;
    } catch (...) {
    }

    std::array<char, 512> fallback{};
    std::size_t pos = 0u;
    const std::size_t max_prefix =
        prefix.size() < fallback.size() ? prefix.size() : fallback.size();
    if (max_prefix > 0u) {
        std::copy_n(prefix.data(), max_prefix, fallback.data());
        pos = max_prefix;
    }
    if (pos < fallback.size()) {
        pos += vise::core::format_fault_report_into(
            report, fallback.data() + pos, fallback.size() - pos);
    }
    sink(log_context, VISE_LOG_ERROR, {fallback.data(), pos});
}

struct StartInvokeContext {
    vise_plugin_entry_fn entry;
    const vise_host_api_v1* api;
    vise_plugin_info_v1* info;
    vise_status_t status;
};

void invoke_start_thunk(void* user)
{
    auto& ctx = *static_cast<StartInvokeContext*>(user);
    ctx.status = ctx.entry(ctx.api, ctx.info);
}

struct TickInvokeContext {
    vise_tick_fn callback;
    void* user;
    double dt_seconds;
};

void invoke_tick_thunk(void* user)
{
    const auto& ctx = *static_cast<const TickInvokeContext*>(user);
    ctx.callback(ctx.user, ctx.dt_seconds);
}

struct UiInvokeContext {
    vise_ui_fn callback;
    void* user;
};

void invoke_ui_thunk(void* user)
{
    const auto& ctx = *static_cast<const UiInvokeContext*>(user);
    ctx.callback(ctx.user);
}

struct ShutdownInvokeContext {
    vise_plugin_shutdown_fn shutdown;
    const vise_host_api_v1* api;
};

void invoke_shutdown_thunk(void* user)
{
    const auto& ctx = *static_cast<const ShutdownInvokeContext*>(user);
    ctx.shutdown(ctx.api);
}

struct EventInvokeContext {
    vise_event_fn callback;
    void* user;
    vise_str_view_t name;
    vise_str_view_t payload_json;
};

void invoke_event_thunk(void* user)
{
    const auto& ctx = *static_cast<const EventInvokeContext*>(user);
    ctx.callback(ctx.user, ctx.name, ctx.payload_json);
}

struct ScriptInvokeContext {
    vise_script_fn callback;
    void* user;
};

void invoke_script_thunk(void* user)
{
    const auto& ctx = *static_cast<const ScriptInvokeContext*>(user);
    ctx.callback(ctx.user);
}

struct HudInvokeContext {
    vise_hud_fn callback;
    void* user;
    const vise_draw_api_v1* draw;
};

void invoke_hud_thunk(void* user)
{
    const auto& ctx = *static_cast<const HudInvokeContext*>(user);
    ctx.callback(ctx.user, ctx.draw);
}

struct KeyInvokeContext {
    vise_key_fn callback;
    void* user;
    uint32_t vk_code;
    int32_t down;
    uint32_t modifiers;
};

void invoke_key_thunk(void* user)
{
    const auto& ctx = *static_cast<const KeyInvokeContext*>(user);
    ctx.callback(ctx.user, ctx.vk_code, ctx.down, ctx.modifiers);
}

struct PauseSelectInvokeContext {
    vise_pause_select_fn callback;
    void* user;
    vise_handle_t entry;
    int32_t handled = 0;
    bool cpp_exception = false;
};

void invoke_pause_select_thunk(void* user)
{
    auto& ctx = *static_cast<PauseSelectInvokeContext*>(user);
    try {
        ctx.handled = ctx.callback(ctx.user, ctx.entry);
    } catch (...) {
        ctx.cpp_exception = true;
    }
}

struct PauseCommandInvokeContext {
    vise_pause_command_fn callback;
    void* user;
    vise_handle_t entry;
    const vise_pause_command_v1* command;
    int32_t handled = 0;
    bool cpp_exception = false;
};

void invoke_pause_command_thunk(void* user)
{
    auto& ctx = *static_cast<PauseCommandInvokeContext*>(user);
    try {
        ctx.handled = ctx.callback(ctx.user, ctx.entry, ctx.command);
    } catch (...) {
        ctx.cpp_exception = true;
    }
}

bool valid_pause_label(vise_str_view_t label) noexcept
{
    if (!label.data || label.len == 0u || label.len > Core::max_pause_label)
        return false;
    for (std::size_t i = 0; i < label.len; ++i) {
        const auto ch = static_cast<unsigned char>(label.data[i]);
        if (ch < 0x20u || ch == 0x7Fu)
            return false;
    }
    return true;
}

bool has_embedded_nul(const char* data, std::size_t len) noexcept
{
    return len > 0u && std::memchr(data, '\0', len) != nullptr;
}

bool valid_event_name(vise_str_view_t name, bool allow_wildcard) noexcept
{
    if (!name.data || name.len == 0u || name.len > Core::max_event_name)
        return false;
    if (has_embedded_nul(name.data, name.len))
        return false;
    if (!allow_wildcard && name.len == 1u && name.data[0] == '*')
        return false;
    return true;
}

bool valid_event_payload(vise_str_view_t payload) noexcept
{
    if (payload.len == 0u)
        return true;
    if (!payload.data || payload.len > Core::max_event_payload)
        return false;
    return !has_embedded_nul(payload.data, payload.len);
}

constexpr uint32_t valid_event_emit_flags =
    VISE_EVENT_EMIT_DEFERRED | VISE_EVENT_EMIT_EXCLUDE_SELF;

// The HUD/key callbacks running on this thread, innermost first, so a stop() made
// from inside one does not wait for itself.
struct AsyncCallbackFrame {
    const void* owner;
    const AsyncCallbackFrame* prev;
};

thread_local const AsyncCallbackFrame* t_async_frames = nullptr;

struct AsyncFrameGuard {
    AsyncCallbackFrame frame;
    explicit AsyncFrameGuard(const void* owner) noexcept : frame{owner, t_async_frames}
    {
        t_async_frames = &frame;
    }
    ~AsyncFrameGuard() { t_async_frames = frame.prev; }
    AsyncFrameGuard(const AsyncFrameGuard&) = delete;
    AsyncFrameGuard& operator=(const AsyncFrameGuard&) = delete;
};

uint32_t own_async_frames(const void* owner) noexcept
{
    uint32_t count = 0u;
    for (const auto* frame = t_async_frames; frame; frame = frame->prev) {
        if (frame->owner == owner)
            ++count;
    }
    return count;
}

} // namespace

Core::Core(LogSink sink, void* log_context, bool enable_overlay) noexcept
    : sink_(sink), log_context_(log_context), overlay_enabled_(enable_overlay)
{
}

bool Core::overlay_enabled() const noexcept
{
    return overlay_enabled_.load(std::memory_order_acquire);
}

void Core::set_overlay_enabled(bool enabled) noexcept
{
    overlay_enabled_.store(enabled, std::memory_order_release);
}

std::size_t Core::ui_count() const noexcept
{
    return ui_count_;
}

std::size_t Core::event_subscription_count() const noexcept
{
    std::scoped_lock lock(event_mutex_);
    return event_count_;
}

bool Core::has_event_subscription(std::string_view name) const noexcept
{
    std::scoped_lock lock(event_mutex_);
    return std::any_of(event_slots_.begin(), event_slots_.end(), [name](const EventSlot& slot) {
        return slot.owner && !slot.wildcard && std::string_view(slot.name.data(), slot.name_len) == name;
    });
}

std::size_t Core::script_count() const noexcept
{
    return script_count_;
}

std::size_t Core::hud_count() const noexcept
{
    std::scoped_lock lock(hud_mutex_);
    return hud_count_;
}

std::size_t Core::key_count() const noexcept
{
    std::scoped_lock lock(key_mutex_);
    return key_count_;
}

std::size_t Core::pause_entry_count() const noexcept
{
    std::scoped_lock lock(pause_mutex_);
    return pause_count_;
}

std::size_t Core::hook_count() const noexcept
{
    std::scoped_lock lock(hook_mutex_);
    return hook_count_;
}

void Core::set_hooks_enabled(bool enabled) noexcept
{
    hooks_enabled_.store(enabled, std::memory_order_release);
}

bool Core::hooks_enabled() const noexcept
{
    return hooks_enabled_.load(std::memory_order_acquire) && has_target_image() &&
           vise::core::EntryHook::supported();
}

void Core::set_vise_settings_backend(const ViseSettingsBackend* backend) noexcept
{
    std::scoped_lock lock(pause_mutex_);
    if (backend)
        vise_settings_backend_ = *backend;
    else
        vise_settings_backend_ = {};
}

void Core::set_pause_menu_backend(const PauseMenuBackend* backend) noexcept
{
    std::scoped_lock lock(pause_mutex_);
    if (backend) {
        pause_backend_ = *backend;
        pause_menu_enabled_ = true;
    } else {
        plugins_open_ = false;
        plugins_native_return_armed_.store(false, std::memory_order_release);
        plugins_transition_mask_.store(false, std::memory_order_release);
        pause_backend_ = {};
        pause_menu_enabled_ = false;
    }
}

void Core::set_pause_menu_enabled(bool enabled) noexcept
{
    std::scoped_lock lock(pause_mutex_);
    pause_menu_enabled_ = enabled;
    if (!enabled) {
        plugins_open_ = false;
        plugins_native_return_armed_.store(false, std::memory_order_release);
        plugins_transition_mask_.store(false, std::memory_order_release);
        pause_backend_ = {};
    }
}

bool Core::pause_menu_enabled() const noexcept
{
    std::scoped_lock lock(pause_mutex_);
    return pause_menu_enabled_;
}

vise_status_t Core::emit_event(std::string_view name, std::string_view payload_json,
                               uint32_t flags) noexcept
{
    const vise_str_view_t name_view{name.data(), name.size()};
    const vise_str_view_t payload_view{payload_json.empty() ? nullptr : payload_json.data(),
                                       payload_json.size()};
    return emit_event_impl(nullptr, name_view, payload_view, flags);
}

void Core::set_native_registry(const vise::core::NativeRegistry* registry) noexcept
{
    native_registry_ = registry;
}

const vise::core::NativeRegistry* Core::native_registry() const noexcept
{
    return native_registry_;
}

bool Core::set_log_history(const vise::core::LogHistory* history) noexcept
{
    // A plugin thread may be inside read_log with the old pointer, so the history
    // only changes while no plugin exists.
    if (plugin_objects_.load(std::memory_order_acquire) != 0u)
        return false;
    log_history_.store(history, std::memory_order_release);
    return true;
}

const vise::core::LogHistory* Core::log_history() const noexcept
{
    return log_history_.load(std::memory_order_acquire);
}

bool Core::natives_enabled() const noexcept
{
    return native_registry_ != nullptr;
}

void Core::set_menu_open(bool open) noexcept
{
    menu_open_.store(open, std::memory_order_release);
}

bool Core::menu_open() const noexcept
{
    return menu_open_.load(std::memory_order_acquire);
}

void Core::set_target_image(uint64_t base_address, uint64_t image_size, uint32_t coff_timestamp,
                            std::string_view build) noexcept
{
    has_target_image_.store(false, std::memory_order_release);
    target_base_address_ = base_address;
    target_image_size_ = image_size;
    target_coff_timestamp_ = coff_timestamp;
    const std::size_t copy_len =
        build.size() < target_build_.size() ? build.size() : target_build_.size();
    target_build_.fill('\0');
    if (copy_len > 0u)
        std::memcpy(target_build_.data(), build.data(), copy_len);
    target_build_len_ = copy_len;
    has_target_image_.store(base_address != 0u && image_size != 0u, std::memory_order_release);
}

void Core::clear_target_image() noexcept
{
    has_target_image_.store(false, std::memory_order_release);
    target_base_address_ = 0u;
    target_image_size_ = 0u;
    target_coff_timestamp_ = 0u;
    target_build_.fill('\0');
    target_build_len_ = 0u;
}

bool Core::has_target_image() const noexcept
{
    return has_target_image_.load(std::memory_order_acquire);
}

Core::Slot* Core::find(vise_handle_t handle) noexcept
{
    if (handle.id == 0 || handle.id > slots_.size())
        return nullptr;

    auto& slot = slots_[handle.id - 1];
    if (!slot.owner || slot.generation != handle.generation)
        return nullptr;
    return &slot;
}

void Core::erase(Slot& slot) noexcept
{
    const auto id = static_cast<uint32_t>(&slot - slots_.data() + 1);
    const auto end = order_.begin() + count_;
    const auto position = std::find_if(order_.begin(), end,
                                       [id](vise_handle_t handle) { return handle.id == id; });
    if (position != end) {
        std::move(position + 1, end, position);
        --count_;
    }
    const auto generation = slot.generation;
    slot = Slot{};
    slot.generation = generation;
}

Core::UiSlot* Core::find_ui(vise_handle_t handle) noexcept
{
    constexpr auto first_ui_id = static_cast<uint32_t>(tick_capacity + 1);
    constexpr auto last_ui_id = static_cast<uint32_t>(tick_capacity + ui_capacity);
    if (handle.id < first_ui_id || handle.id > last_ui_id)
        return nullptr;

    auto& slot = ui_slots_[handle.id - first_ui_id];
    if (!slot.owner || slot.generation != handle.generation)
        return nullptr;
    return &slot;
}

void Core::erase_ui(UiSlot& slot) noexcept
{
    const auto index = static_cast<std::size_t>(&slot - ui_slots_.data());
    const auto id = static_cast<uint32_t>(tick_capacity + 1 + index);
    const auto end = ui_order_.begin() + ui_count_;
    const auto position = std::find_if(ui_order_.begin(), end,
                                       [id](vise_handle_t handle) { return handle.id == id; });
    if (position != end) {
        std::move(position + 1, end, position);
        --ui_count_;
    }
    const auto generation = slot.generation;
    slot = UiSlot{};
    slot.generation = generation;
}

void Core::clear(Plugin& owner) noexcept
{
    for (auto& slot : slots_) {
        if (slot.owner == &owner)
            erase(slot);
    }
    for (auto& slot : ui_slots_) {
        if (slot.owner == &owner)
            erase_ui(slot);
    }
    for (auto& slot : script_slots_) {
        if (slot.owner == &owner)
            erase_script(slot, true);
    }
    {
        std::scoped_lock lock(event_mutex_);
        for (auto& slot : event_slots_) {
            if (slot.owner == &owner)
                erase_event_locked(slot);
        }
        for (auto& queued : event_queue_) {
            if (queued.sender == &owner)
                queued.sender = nullptr;
        }
    }
    {
        std::scoped_lock lock(hud_mutex_);
        for (auto& slot : hud_slots_) {
            if (slot.owner == &owner)
                erase_hud_locked(slot);
        }
    }
    {
        std::scoped_lock lock(key_mutex_);
        for (auto& slot : key_slots_) {
            if (slot.owner == &owner)
                erase_key_locked(slot);
        }
    }
    std::array<uint32_t, pause_capacity> removed_pause_rows{};
    std::size_t removed_pause_count = 0u;
    {
        std::scoped_lock lock(pause_mutex_);
        for (auto& slot : pause_slots_) {
            if (slot.owner == &owner) {
                const uint32_t row_id = erase_pause_locked(slot);
                if (row_id != 0u && removed_pause_count < removed_pause_rows.size())
                    removed_pause_rows[removed_pause_count++] = row_id;
            }
        }
    }
    remove_backend_rows(removed_pause_rows, removed_pause_count);
    remove_hooks(owner);
    {
        std::scoped_lock lock(async_fault_mutex_);
        std::erase_if(async_faults_,
                      [&owner](const AsyncFault& entry) { return entry.owner == &owner; });
    }
}

void Core::script_fiber_trampoline(void* slot_ptr)
{
    auto& slot = *static_cast<ScriptSlot*>(slot_ptr);
    const uint32_t generation = slot.generation;
    ScriptInvokeContext invoke_ctx{slot.callback, slot.user};
    const auto report = vise::core::invoke_guarded(invoke_script_thunk, &invoke_ctx);
    // The script unregistered itself and the slot may now hold another script.
    if (slot.generation != generation || !slot.owner)
        return;
    if (report.faulted) {
        slot.faulted = true;
        slot.fault_report = report;
    }
    slot.finished = true;
}

Core::ScriptSlot* Core::find_script(vise_handle_t handle) noexcept
{
    constexpr auto first_script_id =
        static_cast<uint32_t>(tick_capacity + ui_capacity + event_capacity + 1);
    constexpr auto last_script_id =
        static_cast<uint32_t>(tick_capacity + ui_capacity + event_capacity + script_capacity);
    if (handle.id < first_script_id || handle.id > last_script_id)
        return nullptr;

    auto& slot = script_slots_[handle.id - first_script_id];
    if (!slot.owner || slot.generation != handle.generation)
        return nullptr;
    return &slot;
}

void Core::erase_script(ScriptSlot& slot, bool cancel_fiber) noexcept
{
    const auto generation = slot.generation;
    const auto fiber_handle = slot.fiber_handle;
    const bool had_owner = slot.owner != nullptr;
    slot = ScriptSlot{};
    slot.generation = generation;
    if (had_owner && script_count_ > 0u)
        --script_count_;
    if (cancel_fiber && vise_handle_valid(fiber_handle))
        (void)fiber_scheduler_.cancel(fiber_handle);
}

vise_status_t Core::add_script(Plugin& owner, vise_script_fn callback, void* user,
                               vise_handle_t& handle) noexcept
{
    ScriptSlot* available = nullptr;
    for (auto& slot : script_slots_) {
        if (slot.owner == &owner && slot.callback == callback && slot.user == user)
            return VISE_ERR_ALREADY_REGISTERED;
        if (!available && !slot.owner && slot.generation < std::numeric_limits<uint32_t>::max())
            available = &slot;
    }
    if (!available) {
        note_script_pool_exhausted();
        return VISE_ERR_OUT_OF_MEMORY;
    }

    const auto index = static_cast<std::size_t>(available - script_slots_.data());
    const auto id = static_cast<uint32_t>(tick_capacity + ui_capacity + event_capacity + 1 + index);
    const auto generation = available->generation + 1u;

    *available = ScriptSlot{};
    available->core = this;
    available->owner = &owner;
    available->callback = callback;
    available->user = user;
    available->generation = generation;

    vise_handle_t fiber_handle{};
    const auto status = fiber_scheduler_.spawn(&Core::script_fiber_trampoline, available,
                                               &fiber_handle);
    if (status != VISE_OK) {
        *available = ScriptSlot{};
        available->generation = generation;
        if (status == VISE_ERR_OUT_OF_MEMORY)
            note_script_pool_exhausted();
        return status;
    }

    available->fiber_handle = fiber_handle;
    ++script_count_;
    script_pool_warned_ = false;
    handle = {id, generation};
    return VISE_OK;
}

void Core::note_script_pool_exhausted() noexcept
{
    if (script_pool_warned_)
        return;
    script_pool_warned_ = true;
    char message[160];
    const int wrote = std::snprintf(
        message, sizeof(message),
        "script fiber pool exhausted: %llu active, max_fibers %llu",
        static_cast<unsigned long long>(fiber_scheduler_.active_count()),
        static_cast<unsigned long long>(vise::core::FiberScheduler::max_fibers));
    if (wrote > 0)
        log(VISE_LOG_WARN, message);
}

void Core::log_callback_limit(const char* kind, std::size_t capacity) const noexcept
{
    char message[128];
    const int wrote = std::snprintf(message, sizeof(message),
                                    "%s callback limit reached (%zu)", kind, capacity);
    if (wrote > 0)
        log(VISE_LOG_WARN, message);
}

Core::HudSlot* Core::find_hud_locked(vise_handle_t handle) noexcept
{
    constexpr auto first_hud_id = static_cast<uint32_t>(
        tick_capacity + ui_capacity + event_capacity + script_capacity + 1);
    constexpr auto last_hud_id = static_cast<uint32_t>(
        tick_capacity + ui_capacity + event_capacity + script_capacity + hud_capacity);
    if (handle.id < first_hud_id || handle.id > last_hud_id)
        return nullptr;

    auto& slot = hud_slots_[handle.id - first_hud_id];
    if (!slot.owner || slot.generation != handle.generation)
        return nullptr;
    return &slot;
}

void Core::erase_hud_locked(HudSlot& slot) noexcept
{
    const auto index = static_cast<std::size_t>(&slot - hud_slots_.data());
    const auto id = static_cast<uint32_t>(
        tick_capacity + ui_capacity + event_capacity + script_capacity + 1 + index);
    const auto end = hud_order_.begin() + hud_count_;
    const auto position = std::find_if(hud_order_.begin(), end,
                                       [id](vise_handle_t handle) { return handle.id == id; });
    if (position != end) {
        std::move(position + 1, end, position);
        --hud_count_;
    }
    slot = HudSlot{nullptr, nullptr, nullptr, slot.generation};
}

vise_status_t Core::add_hud(Plugin& owner, vise_hud_fn callback, void* user,
                            vise_handle_t& handle) noexcept
{
    {
        std::scoped_lock lock(hud_mutex_);
        HudSlot* available = nullptr;
        for (auto& slot : hud_slots_) {
            if (slot.owner == &owner && slot.callback == callback && slot.user == user)
                return VISE_ERR_ALREADY_REGISTERED;
            if (!available && !slot.owner && slot.generation < std::numeric_limits<uint32_t>::max())
                available = &slot;
        }
        if (available) {
            const auto index = static_cast<std::size_t>(available - hud_slots_.data());
            const auto id = static_cast<uint32_t>(
                tick_capacity + ui_capacity + event_capacity + script_capacity + 1 + index);
            const auto generation = available->generation + 1u;
            *available = HudSlot{&owner, callback, user, generation};
            handle = {id, generation};
            hud_order_[hud_count_++] = handle;
            return VISE_OK;
        }
    }
    log_callback_limit("hud", hud_capacity);
    return VISE_ERR_OUT_OF_MEMORY;
}

Core::KeySlot* Core::find_key_locked(vise_handle_t handle) noexcept
{
    constexpr auto first_key_id = static_cast<uint32_t>(
        tick_capacity + ui_capacity + event_capacity + script_capacity + hud_capacity + 1);
    constexpr auto last_key_id = static_cast<uint32_t>(
        tick_capacity + ui_capacity + event_capacity + script_capacity + hud_capacity +
        key_capacity);
    if (handle.id < first_key_id || handle.id > last_key_id)
        return nullptr;

    auto& slot = key_slots_[handle.id - first_key_id];
    if (!slot.owner || slot.generation != handle.generation)
        return nullptr;
    return &slot;
}

void Core::erase_key_locked(KeySlot& slot) noexcept
{
    const auto index = static_cast<std::size_t>(&slot - key_slots_.data());
    const auto id = static_cast<uint32_t>(
        tick_capacity + ui_capacity + event_capacity + script_capacity + hud_capacity + 1 + index);
    const auto end = key_order_.begin() + key_count_;
    const auto position = std::find_if(key_order_.begin(), end,
                                       [id](vise_handle_t handle) { return handle.id == id; });
    if (position != end) {
        std::move(position + 1, end, position);
        --key_count_;
    }
    slot = KeySlot{nullptr, nullptr, nullptr, slot.generation};
}

vise_status_t Core::add_key(Plugin& owner, vise_key_fn callback, void* user,
                            vise_handle_t& handle) noexcept
{
    {
        std::scoped_lock lock(key_mutex_);
        KeySlot* available = nullptr;
        for (auto& slot : key_slots_) {
            if (slot.owner == &owner && slot.callback == callback && slot.user == user)
                return VISE_ERR_ALREADY_REGISTERED;
            if (!available && !slot.owner && slot.generation < std::numeric_limits<uint32_t>::max())
                available = &slot;
        }
        if (available) {
            const auto index = static_cast<std::size_t>(available - key_slots_.data());
            const auto id = static_cast<uint32_t>(
                tick_capacity + ui_capacity + event_capacity + script_capacity + hud_capacity + 1 + index);
            const auto generation = available->generation + 1u;
            *available = KeySlot{&owner, callback, user, generation};
            handle = {id, generation};
            key_order_[key_count_++] = handle;
            return VISE_OK;
        }
    }
    log_callback_limit("key", key_capacity);
    return VISE_ERR_OUT_OF_MEMORY;
}

Core::PauseSlot* Core::find_pause_locked(vise_handle_t handle) noexcept
{
    constexpr auto first_pause_id = static_cast<uint32_t>(
        tick_capacity + ui_capacity + event_capacity + script_capacity + hud_capacity +
        key_capacity + 1);
    constexpr auto last_pause_id = static_cast<uint32_t>(
        tick_capacity + ui_capacity + event_capacity + script_capacity + hud_capacity +
        key_capacity + pause_capacity);
    if (handle.id < first_pause_id || handle.id > last_pause_id)
        return nullptr;

    auto& slot = pause_slots_[handle.id - first_pause_id];
    if (!slot.owner || slot.generation != handle.generation)
        return nullptr;
    return &slot;
}

Core::PauseSlot* Core::find_pause_by_row_locked(uint32_t backend_row_id) noexcept
{
    if (backend_row_id == 0u)
        return nullptr;
    for (auto& slot : pause_slots_) {
        if (slot.owner && slot.backend_row_id == backend_row_id)
            return &slot;
    }
    return nullptr;
}

vise_handle_t Core::pause_handle_for_slot(const PauseSlot& slot) const noexcept
{
    const auto index = static_cast<std::size_t>(&slot - pause_slots_.data());
    const auto id = static_cast<uint32_t>(
        tick_capacity + ui_capacity + event_capacity + script_capacity + hud_capacity +
        key_capacity + 1 + index);
    return {id, slot.generation};
}

uint32_t Core::erase_pause_locked(PauseSlot& slot) noexcept
{
    const uint32_t generation = slot.generation;
    const uint32_t row_id = slot.backend_row_id;
    const bool active = slot.page_active;
    if (slot.owner && pause_count_ > 0u)
        --pause_count_;
    slot = PauseSlot{};
    slot.generation = generation;
    if (row_id != 0u && row_id == plugins_row_) {
        if (find_pause_by_row_locked(row_id)) {
            // The shared native row survives a plugin stop or callback fault.
            if (active && pause_backend_.set_page_active)
                (void)pause_backend_.set_page_active(pause_backend_.user, row_id, false, true);
            sync_plugins_child_active_locked();
            return 0u;
        }
        plugins_open_ = false;
        plugins_native_return_armed_.store(false, std::memory_order_release);
        plugins_transition_mask_.store(false, std::memory_order_release);
        plugins_row_ = 0u;
        plugins_ = {};
    }
    sync_plugins_child_active_locked();
    return row_id;
}

void Core::remove_backend_rows(const std::array<uint32_t, pause_capacity>& rows,
                               std::size_t count) noexcept
{
    if (count == 0u)
        return;
    PauseMenuBackend backend{};
    {
        std::scoped_lock lock(pause_mutex_);
        backend = pause_backend_;
    }
    if (!backend.remove_row)
        return;
    for (std::size_t i = 0; i < count; ++i) {
        if (rows[i] != 0u)
            (void)backend.remove_row(backend.user, rows[i]);
    }
}

vise_status_t Core::add_pause_entry(Plugin& owner, const vise_pause_entry_desc_v1& desc,
                                    vise_handle_t& handle) noexcept
{
    const std::string_view label(desc.label.data, desc.label.len);
    std::unique_lock lock(pause_mutex_);
    if (!pause_menu_enabled_)
        return VISE_ERR_NOT_SUPPORTED;

    PauseSlot* available = nullptr;
    for (auto& slot : pause_slots_) {
        if (slot.owner) {
            if (std::string_view(slot.label.data(), slot.label_len) == label)
                return VISE_ERR_ALREADY_REGISTERED;
        } else if (!available && slot.generation < std::numeric_limits<uint32_t>::max()) {
            available = &slot;
        }
    }
    if (!available) {
        lock.unlock();
        log_callback_limit("pause", pause_capacity);
        return VISE_ERR_OUT_OF_MEMORY;
    }

    const bool has_icon = desc.size >= VISE_PAUSE_ENTRY_DESC_ICON_SIZE;
    const uint32_t icon_kind = has_icon ? desc.icon_kind :
        static_cast<uint32_t>(VISE_PAUSE_ICON_DEFAULT);
    const uint32_t icon_index = icon_kind == VISE_PAUSE_ICON_STOCK ? desc.icon_index : 5u;
    const auto is_legacy_top_level_plugin = [](const Plugin& plugin) noexcept {
        const auto& info = plugin.info_;
        if (!info.name.data || info.name.len == 0u)
            return false;
        constexpr std::string_view native_quit = "nativequit";
        if (info.name.len != native_quit.size())
            return false;
        for (std::size_t i = 0; i < native_quit.size(); ++i) {
            unsigned char c = static_cast<unsigned char>(info.name.data[i]);
            if (c >= 'A' && c <= 'Z')
                c = static_cast<unsigned char>(c - 'A' + 'a');
            if (static_cast<char>(c) != native_quit[i])
                return false;
        }
        return true;
    };
    const bool force_bundled = (desc.flags & VISE_PAUSE_ENTRY_FLAG_BUNDLED) != 0u;
    if (force_bundled && !pause_backend_.plugins_ready)
        return VISE_ERR_NOT_SUPPORTED;
    const bool owner_has_top_level = std::any_of(
        pause_slots_.begin(), pause_slots_.end(),
        [&owner](const PauseSlot& slot) noexcept {
            return slot.owner == &owner && slot.top_level;
        });
    const bool legacy_top_level =
        !force_bundled && !owner_has_top_level && is_legacy_top_level_plugin(owner);
    const bool bundled = pause_backend_.plugins_ready &&
                         (desc.flags & VISE_PAUSE_ENTRY_FLAG_TOP_LEVEL) == 0u &&
                         !legacy_top_level;
    uint32_t row_id = 0u;
    bool direct = false;
    if (bundled) {
        const auto direct_count = static_cast<std::size_t>(
            std::count_if(pause_slots_.begin(), pause_slots_.end(),
                          [](const PauseSlot& slot) { return slot.owner && slot.direct; }));
        if (!force_bundled && direct_count < pause_backend_.direct_rows && pause_backend_.add_row_ex) {
            // No free native row is not an error here: the entry goes to the list.
            direct = pause_backend_.add_row_ex(pause_backend_.user, label, icon_kind, icon_index,
                         has_icon ? desc.icon_key : 0u, &row_id) == VISE_OK && row_id != 0u;
        }
        if (!direct)
            row_id = plugins_row_;
    }
    if (!row_id) {
        if (pause_backend_.add_row_ex || pause_backend_.add_row) {
            if (!bundled && !pause_backend_.add_row_ex &&
                icon_kind == VISE_PAUSE_ICON_STOCK && icon_index != 5u)
                return VISE_ERR_NOT_SUPPORTED;
            const std::string_view title = bundled ? "VISE Plugins" : label;
            const auto status = pause_backend_.add_row_ex
                ? pause_backend_.add_row_ex(pause_backend_.user, title,
                      bundled ? static_cast<uint32_t>(VISE_PAUSE_ICON_DEFAULT) : icon_kind,
                      bundled ? 5u : icon_index, !bundled && has_icon ? desc.icon_key : 0u, &row_id)
                : pause_backend_.add_row(pause_backend_.user, title, &row_id);
            if (status != VISE_OK)
                return status;
            if (!row_id)
                return VISE_ERR_INTERNAL;
        } else {
            row_id = next_synthetic_pause_row_id_++;
            if (!row_id)
                row_id = next_synthetic_pause_row_id_++;
        }
        if (bundled)
            plugins_row_ = row_id;
    }

    const uint32_t generation = available->generation + 1u;
    *available = PauseSlot{};
    available->owner = &owner;
    available->on_select = desc.on_select;
    available->on_command = desc.on_command;
    available->user = desc.user;
    available->generation = generation;
    available->backend_row_id = row_id;
    available->icon_kind = icon_kind;
    available->icon_index = icon_index;
    available->direct = direct;
    available->top_level = !bundled;
    available->page_active = false;
    std::memcpy(available->label.data(), label.data(), label.size());
    available->label_len = label.size();
    ++pause_count_;
    handle = pause_handle_for_slot(*available);
    return VISE_OK;
}

Core::HookSlot* Core::find_hook_locked(vise_handle_t handle) noexcept
{
    constexpr auto first_hook_id = static_cast<uint32_t>(
        tick_capacity + ui_capacity + event_capacity + script_capacity + hud_capacity +
        key_capacity + pause_capacity + 1);
    if (handle.id < first_hook_id || handle.id - first_hook_id >= hook_capacity)
        return nullptr;

    auto& slot = hook_slots_[handle.id - first_hook_id];
    if (!slot.owner || slot.generation != handle.generation)
        return nullptr;
    return &slot;
}

vise_handle_t Core::hook_handle_for_slot(const HookSlot& slot) const noexcept
{
    const auto index = static_cast<std::size_t>(&slot - hook_slots_.data());
    const auto id = static_cast<uint32_t>(
        tick_capacity + ui_capacity + event_capacity + script_capacity + hud_capacity +
        key_capacity + pause_capacity + 1 + index);
    return {id, slot.generation};
}

vise_status_t Core::add_hook(Plugin& owner, const vise_hook_desc_v1& desc,
                             vise_handle_t& handle) noexcept
{
    using vise::core::EntryHookResult;
    if (!hooks_enabled())
        return VISE_ERR_NOT_SUPPORTED;
    // The whole 5-byte jump has to lie inside the image.
    if (desc.target_rva >= target_image_size_ ||
        target_image_size_ - desc.target_rva < vise::core::EntryPlan::patch_len)
        return VISE_ERR_INVALID_ARG;
    void* const target =
        reinterpret_cast<void*>(static_cast<std::uintptr_t>(target_base_address_ + desc.target_rva));

    EntryHookResult result = EntryHookResult::ok;
    const char* reason = nullptr;
    bool hook_limit_hit = false;
    {
        std::scoped_lock lock(hook_mutex_);
        // The plugin's own stop takes this lock after it leaves the running state.
        const auto state = owner.state_.load(std::memory_order_acquire);
        if (state != Plugin::State::starting && state != Plugin::State::running)
            return VISE_ERR_UNAVAILABLE;

        HookSlot* available = nullptr;
        for (auto& slot : hook_slots_) {
            if (slot.hook.installed() && slot.rva == desc.target_rva) {
                // The same plugin already owns this RVA. A different plugin may
                // chain: its trampoline continues at this hook's jump target.
                if (slot.owner == &owner)
                    return VISE_ERR_ALREADY_REGISTERED;
                // A hook left behind by a stopped plugin gets one more try at removal.
                // If it will not come out, the RVA stays taken.
                if (slot.owner == nullptr && !slot.hook.uninstall())
                    return VISE_ERR_ALREADY_REGISTERED;
            }
            if (!available && !slot.hook.installed() &&
                slot.generation < std::numeric_limits<uint32_t>::max())
                available = &slot;
        }
        if (!available) {
            hook_limit_hit = true;
        } else {
            result = available->hook.install(target, desc.detour, {desc.expected, desc.expected_len},
                                             desc.original, &reason);
            if (result == EntryHookResult::ok) {
                ++available->generation;
                available->owner = &owner;
                available->rva = desc.target_rva;
                ++hook_count_;
                handle = hook_handle_for_slot(*available);
                owner.used_hooks_.store(true, std::memory_order_release);
            }
        }
    }
    if (hook_limit_hit) {
        log_callback_limit("hook", hook_capacity);
        return VISE_ERR_OUT_OF_MEMORY;
    }

    if (reason != nullptr) {
        char message[224];
        std::snprintf(message, sizeof(message), "hook at image+0x%llx %s: %s",
                      static_cast<unsigned long long>(desc.target_rva),
                      result == EntryHookResult::ok ? "installed, but" : "refused", reason);
        log(VISE_LOG_WARN, message);
    }
    switch (result) {
    case EntryHookResult::ok:           return VISE_OK;
    case EntryHookResult::bad_address:  return VISE_ERR_INVALID_ARG;
    case EntryHookResult::bytes_differ: return VISE_ERR_NOT_FOUND;
    case EntryHookResult::unsupported:  return VISE_ERR_NOT_SUPPORTED;
    case EntryHookResult::no_memory:    return VISE_ERR_OUT_OF_MEMORY;
    case EntryHookResult::busy:         return VISE_ERR_UNAVAILABLE;
    }
    return VISE_ERR_INTERNAL;
}

vise_status_t Core::remove_hook(Plugin& owner, vise_handle_t handle) noexcept
{
    std::scoped_lock lock(hook_mutex_);
    auto* slot = find_hook_locked(handle);
    if (!slot || slot->owner != &owner)
        return VISE_ERR_NOT_FOUND;
    if (!slot->hook.uninstall())
        return VISE_ERR_UNAVAILABLE;
    slot->owner = nullptr;
    --hook_count_;
    return VISE_OK;
}

void Core::remove_hooks(Plugin& owner) noexcept
{
    std::size_t left_behind = 0u;
    std::size_t still_armed = 0u;
    {
        std::scoped_lock lock(hook_mutex_);
        for (auto& slot : hook_slots_) {
            if (slot.owner != &owner)
                continue;
            // A hook that will not come out stays installed with no owner, and
            // new calls skip the detour. A call already inside it finishes
            // there: the module stays loaded (see Plugin::used_hooks).
            // Where the detour cannot be skipped (PengVIn before ABI 1.6: disarming is removing),
            // it keeps running the stopped plugin's code.
            if (!slot.hook.uninstall()) {
                ++left_behind;
                if (!slot.hook.disarm())
                    ++still_armed;
            }
            slot.owner = nullptr;
            --hook_count_;
        }
    }
    if (left_behind != 0u) {
        char message[200];
        if (still_armed == 0u)
            std::snprintf(message, sizeof(message),
                          "%zu hook(s) of a stopped plugin could not be removed; they stay in place "
                          "and call the original function",
                          left_behind);
        else
            std::snprintf(message, sizeof(message),
                          "%zu hook(s) of a stopped plugin could not be removed, %zu of them still "
                          "run the stopped plugin's code",
                          left_behind, still_armed);
        log(VISE_LOG_WARN, message);
    }
}

vise_status_t Core::remove_pause_entry(Plugin& owner, vise_handle_t handle) noexcept
{
    uint32_t row_id = 0u;
    {
        std::scoped_lock lock(pause_mutex_);
        if (!pause_menu_enabled_)
            return VISE_ERR_NOT_SUPPORTED;
        auto* slot = find_pause_locked(handle);
        if (!slot || slot->owner != &owner)
            return VISE_ERR_NOT_FOUND;
        row_id = erase_pause_locked(*slot);
    }
    std::array<uint32_t, pause_capacity> removed{};
    removed[0] = row_id;
    remove_backend_rows(removed, row_id != 0u ? 1u : 0u);
    return VISE_OK;
}

vise_status_t Core::update_pause_page_state(Plugin& owner, vise_handle_t handle, bool active,
                                            bool restore_focus) noexcept
{
    std::scoped_lock lock(pause_mutex_);
    if (!pause_menu_enabled_)
        return VISE_ERR_NOT_SUPPORTED;
    auto* slot = find_pause_locked(handle);
    if (!slot || slot->owner != &owner)
        return VISE_ERR_NOT_FOUND;
    const bool bundled = slot->backend_row_id == plugins_row_;
    if (plugins_open_) {
        if (active)
            return VISE_ERR_ALREADY_REGISTERED;
        if (bundled)
            return VISE_OK;
    }
    for (const auto& other : pause_slots_) {
        if (other.owner && &other != slot && other.page_active &&
            (active || (bundled && other.backend_row_id == plugins_row_)))
            return VISE_ERR_ALREADY_REGISTERED;
    }
    if (bundled && !active && restore_focus && pause_backend_.plugins_ready &&
        pause_backend_.plugins_ready() &&
        (!pause_backend_.is_pause_open || pause_backend_.is_pause_open(pause_backend_.user))) {
        const auto status = open_plugins_locked(true);
        if (status == VISE_OK) {
            slot->page_active = false;
            plugins_.selection = handle;
            sync_plugins_child_active_locked();
        }
        return status;
    }
    if (pause_backend_.set_page_active) {
        const vise_status_t status = pause_backend_.set_page_active(
            pause_backend_.user, slot->backend_row_id, active, restore_focus);
        if (status != VISE_OK)
            return status;
    }
    slot->page_active = active;
    sync_plugins_child_active_locked();
    return VISE_OK;
}

bool Core::invoke_pause_select(Plugin* owner, vise_handle_t handle, vise_pause_select_fn callback,
                               void* user, bool* out_faulted) noexcept
{
    bool handled = false;
    if (out_faulted)
        *out_faulted = false;
    {
        const AsyncFrameGuard frame(owner);
        PauseSelectInvokeContext invoke_ctx{callback, user, handle, 0, false};
        auto report = vise::core::invoke_guarded(invoke_pause_select_thunk, &invoke_ctx);
        if (!report.faulted && invoke_ctx.cpp_exception) {
            report.faulted = true;
            report.exception_code = 0xE06D7363u;
        }
        if (report.faulted) {
            std::array<uint32_t, pause_capacity> removed{};
            std::size_t removed_count = 0u;
            {
                std::scoped_lock lock(pause_mutex_);
                for (auto& slot : pause_slots_) {
                    if (slot.owner == owner) {
                        const uint32_t row_id = erase_pause_locked(slot);
                        if (row_id != 0u && removed_count < removed.size())
                            removed[removed_count++] = row_id;
                    }
                }
            }
            remove_backend_rows(removed, removed_count);
            record_async_fault(owner, "plugin pause select faulted: ", report);
            if (out_faulted)
                *out_faulted = true;
        } else {
            handled = invoke_ctx.handled != 0;
        }
    }
    end_async_callback(*owner);
    return handled;
}

bool Core::invoke_pause_command(Plugin* owner, vise_handle_t handle,
                                vise_pause_command_fn callback, void* user,
                                const vise_pause_command_v1& command) noexcept
{
    bool handled = false;
    {
        const AsyncFrameGuard frame(owner);
        PauseCommandInvokeContext invoke_ctx{callback, user, handle, &command, 0, false};
        auto report = vise::core::invoke_guarded(invoke_pause_command_thunk, &invoke_ctx);
        if (!report.faulted && invoke_ctx.cpp_exception) {
            report.faulted = true;
            report.exception_code = 0xE06D7363u;
        }
        if (report.faulted) {
            std::array<uint32_t, pause_capacity> removed{};
            std::size_t removed_count = 0u;
            {
                std::scoped_lock lock(pause_mutex_);
                for (auto& slot : pause_slots_) {
                    if (slot.owner == owner) {
                        const uint32_t row_id = erase_pause_locked(slot);
                        if (row_id != 0u && removed_count < removed.size())
                            removed[removed_count++] = row_id;
                    }
                }
            }
            remove_backend_rows(removed, removed_count);
            record_async_fault(owner, "plugin pause command faulted: ", report);
        } else {
            handled = invoke_ctx.handled != 0;
        }
    }
    end_async_callback(*owner);
    return handled;
}

bool Core::dispatch_pause_select(vise_handle_t handle) noexcept
{
    Plugin* owner = nullptr;
    vise_pause_select_fn callback = nullptr;
    void* user = nullptr;
    {
        std::scoped_lock lock(pause_mutex_);
        const auto* slot = find_pause_locked(handle);
        if (!slot || !slot->owner || !slot->on_select)
            return false;
        if (slot->owner->state_.load(std::memory_order_acquire) != Plugin::State::running)
            return false;
        owner = slot->owner;
        callback = slot->on_select;
        user = slot->user;
        begin_async_callback(*owner);
    }
    return invoke_pause_select(owner, handle, callback, user);
}

void Core::sync_plugins_child_active_locked() noexcept
{
    bool any = false;
    if (plugins_row_ != 0u) {
        for (const auto& entry : pause_slots_) {
            if (entry.owner && entry.page_active && entry.backend_row_id == plugins_row_) {
                any = true;
                break;
            }
        }
    }
    plugins_child_active_.store(any, std::memory_order_release);
}

vise_status_t Core::open_plugins_locked(bool from_child) noexcept
{
    if (pause_backend_.set_page_active) {
        const auto status = pause_backend_.set_page_active(
            pause_backend_.user, plugins_row_, true, false);
        if (status != VISE_OK)
            return status;
    }
    const auto selection = plugins_.selection;
    const auto first = plugins_.first;
    const bool gamepad = plugins_.gamepad;
    plugins_ = {};
    plugins_.selection = selection;
    plugins_.first = first;
    plugins_.gamepad = gamepad;
    plugins_.from_child = from_child;
    plugins_open_ = true;
    return VISE_OK;
}

uint32_t Core::pause_entry_backend_row_id(vise_handle_t handle) const noexcept
{
    if (!vise_handle_valid(handle))
        return 0u;
    std::scoped_lock lock(pause_mutex_);
    for (const auto& slot : pause_slots_) {
        const vise_handle_t slot_h = pause_handle_for_slot(slot);
        if (slot.owner && slot_h.id == handle.id && slot_h.generation == handle.generation)
            return slot.backend_row_id;
    }
    return 0u;
}

bool Core::dispatch_pause_select_row(uint32_t backend_row_id) noexcept
{
    Plugin* owner = nullptr;
    vise_handle_t handle{};
    vise_pause_select_fn callback = nullptr;
    void* user = nullptr;
    {
        std::scoped_lock lock(pause_mutex_);
        if (plugins_open_)
            return true;
        if (plugins_row_ && backend_row_id == plugins_row_) {
            for (const auto& entry : pause_slots_) {
                if (entry.page_active)
                    return true;
            }
            if (pause_backend_.plugins_ready && pause_backend_.plugins_ready())
                (void)open_plugins_locked();
            return true;
        }
        const auto* slot = find_pause_by_row_locked(backend_row_id);
        if (!slot || !slot->owner || !slot->on_select)
            return true;
        if (slot->owner->state_.load(std::memory_order_acquire) != Plugin::State::running)
            return true;
        owner = slot->owner;
        handle = pause_handle_for_slot(*slot);
        callback = slot->on_select;
        user = slot->user;
        begin_async_callback(*owner);
    }
    bool faulted = false;
    const bool handled = invoke_pause_select(owner, handle, callback, user, &faulted);
    return faulted || handled;
}

bool Core::dispatch_pause_command(const vise_pause_command_v1& command) noexcept
{
    Plugin* owner = nullptr;
    vise_handle_t handle{};
    vise_pause_command_fn callback = nullptr;
    void* user = nullptr;
    {
        std::scoped_lock lock(pause_mutex_);
        if (plugins_open_)
            return true;
        for (const auto& slot : pause_slots_) {
            if (!slot.owner || !slot.page_active || !slot.on_command)
                continue;
            if (slot.owner->state_.load(std::memory_order_acquire) != Plugin::State::running)
                continue;
            owner = slot.owner;
            handle = pause_handle_for_slot(slot);
            callback = slot.on_command;
            user = slot.user;
            begin_async_callback(*owner);
            break;
        }
    }
    if (!owner)
        return false;
    return invoke_pause_command(owner, handle, callback, user, command);
}

bool Core::dispatch_pause_command_row(uint32_t backend_row_id,
                                      const vise_pause_command_v1& command) noexcept
{
    Plugin* owner = nullptr;
    vise_handle_t handle{};
    vise_pause_command_fn callback = nullptr;
    void* user = nullptr;
    {
        std::scoped_lock lock(pause_mutex_);
        if (plugins_open_ && backend_row_id == plugins_row_)
            return true;
        const auto slot = std::find_if(pause_slots_.begin(), pause_slots_.end(),
            [backend_row_id](const PauseSlot& entry) {
                return entry.page_active && entry.backend_row_id == backend_row_id;
            });
        if (slot == pause_slots_.end() || !slot->owner || !slot->on_command)
            return false;
        if (slot->owner->state_.load(std::memory_order_acquire) != Plugin::State::running)
            return false;
        owner = slot->owner;
        handle = pause_handle_for_slot(*slot);
        callback = slot->on_command;
        user = slot->user;
        begin_async_callback(*owner);
    }
    return invoke_pause_command(owner, handle, callback, user, command);
}

void Core::notify_pause_menu_rebuilt() noexcept
{
    std::scoped_lock lock(pause_mutex_);
    plugins_open_ = false;
    plugins_child_active_.store(false, std::memory_order_release);
    for (auto& slot : pause_slots_)
        slot.page_active = false;
}

void Core::record_async_fault(Plugin* owner, const char* prefix,
                              const vise::core::FaultReport& report) noexcept
{
    if (!owner)
        return;
    std::scoped_lock lock(async_fault_mutex_);
    try {
        for (const auto& existing : async_faults_) {
            if (existing.owner == owner)
                return;
        }
        async_faults_.push_back(AsyncFault{owner, prefix, report});
    } catch (...) {
    }
}

void Core::drain_async_faults() noexcept
{
    std::vector<AsyncFault> batch;
    {
        std::scoped_lock lock(async_fault_mutex_);
        if (async_faults_.empty())
            return;
        batch.swap(async_faults_);
    }
    for (const auto& fault : batch) {
        if (!fault.owner ||
            fault.owner->state_.load(std::memory_order_acquire) == Plugin::State::stopped) {
            continue;
        }
        fault.owner->last_fault_ = fault.report;
        log_fault_message(sink_, log_context_, fault.prefix ? fault.prefix : "plugin faulted: ",
                          fault.report);
        fault.owner->quarantine();
    }
}

Core::EventSlot* Core::find_event_locked(vise_handle_t handle) noexcept
{
    constexpr auto first_event_id = static_cast<uint32_t>(tick_capacity + ui_capacity + 1);
    constexpr auto last_event_id =
        static_cast<uint32_t>(tick_capacity + ui_capacity + event_capacity);
    if (handle.id < first_event_id || handle.id > last_event_id)
        return nullptr;

    auto& slot = event_slots_[handle.id - first_event_id];
    if (!slot.owner || slot.generation != handle.generation)
        return nullptr;
    return &slot;
}

void Core::erase_event_locked(EventSlot& slot) noexcept
{
    const auto index = static_cast<std::size_t>(&slot - event_slots_.data());
    const auto id = static_cast<uint32_t>(tick_capacity + ui_capacity + 1 + index);
    const auto end = event_order_.begin() + event_count_;
    const auto position = std::find_if(event_order_.begin(), end,
                                       [id](vise_handle_t handle) { return handle.id == id; });
    if (position != end) {
        std::move(position + 1, end, position);
        --event_count_;
    }
    const auto generation = slot.generation;
    slot = EventSlot{};
    slot.generation = generation;
}

vise_status_t Core::add_event(Plugin& owner, vise_str_view_t name, vise_event_fn callback,
                              void* user, vise_handle_t& handle) noexcept
{
    const std::string_view name_sv(name.data, name.len);
    const bool wildcard = (name_sv == "*");

    {
        std::scoped_lock lock(event_mutex_);
        EventSlot* available = nullptr;
        for (auto& slot : event_slots_) {
            if (slot.owner == &owner && slot.callback == callback && slot.user == user &&
                slot.name_len == name.len &&
                std::memcmp(slot.name.data(), name.data, name.len) == 0) {
                return VISE_ERR_ALREADY_REGISTERED;
            }

            // Retire an exhausted slot instead of making an old handle valid again.
            if (!available && !slot.owner && slot.generation < std::numeric_limits<uint32_t>::max())
                available = &slot;
        }

        if (available) {
            const auto index = static_cast<std::size_t>(available - event_slots_.data());
            const auto id = static_cast<uint32_t>(tick_capacity + ui_capacity + 1 + index);
            const auto generation = available->generation + 1;
            *available = EventSlot{};
            available->owner = &owner;
            available->callback = callback;
            available->user = user;
            available->generation = generation;
            std::copy_n(name.data, name.len, available->name.data());
            available->name_len = name.len;
            available->wildcard = wildcard;
            handle = {id, generation};
            event_order_[event_count_++] = handle;
            return VISE_OK;
        }
    }
    log_callback_limit("event", event_capacity);
    return VISE_ERR_OUT_OF_MEMORY;
}

vise_status_t Core::emit_event_impl(Plugin* sender, vise_str_view_t name,
                                    vise_str_view_t payload_json, uint32_t flags) noexcept
{
    if (!valid_event_name(name, false) || !valid_event_payload(payload_json))
        return VISE_ERR_INVALID_ARG;
    if ((flags & ~valid_event_emit_flags) != 0u)
        return VISE_ERR_INVALID_ARG;

    const bool deferred = (flags & VISE_EVENT_EMIT_DEFERRED) != 0u;
    const bool exclude_self = (flags & VISE_EVENT_EMIT_EXCLUDE_SELF) != 0u;
    const vise_str_view_t normalized_payload{
        payload_json.len > 0u ? payload_json.data : nullptr,
        payload_json.len,
    };

    std::array<vise_handle_t, event_capacity> pending{};
    std::size_t pending_count = 0;

    {
        std::scoped_lock lock(event_mutex_);
        if (sender != nullptr) {
            const auto st = sender->state_.load(std::memory_order_acquire);
            if (st != Plugin::State::starting && st != Plugin::State::running)
                return VISE_ERR_UNAVAILABLE;
        }

        const bool sender_running =
            (sender == nullptr) ||
            (sender->state_.load(std::memory_order_acquire) == Plugin::State::running);
        const bool can_sync = !deferred && sender_running && event_sync_allowed_ &&
                              (script_thread_id_ == std::this_thread::get_id());

        if (!can_sync) {
            if (event_queue_.size() >= max_queued_events)
                return VISE_ERR_OUT_OF_MEMORY;
            try {
                QueuedEvent queued{};
                queued.name.assign(name.data, name.len);
                if (normalized_payload.len > 0u)
                    queued.payload.assign(normalized_payload.data, normalized_payload.len);
                queued.sender = sender;
                queued.exclude_self = exclude_self;
                event_queue_.push_back(std::move(queued));
                return VISE_OK;
            } catch (...) {
                return VISE_ERR_OUT_OF_MEMORY;
            }
        }

        if (event_emit_depth_ >= max_event_emit_depth)
            return VISE_ERR_UNAVAILABLE;

        const std::string_view name_sv(name.data, name.len);
        for (std::size_t i = 0; i < event_count_; ++i) {
            const auto handle = event_order_[i];
            const auto* slot = find_event_locked(handle);
            if (!slot || !slot->owner)
                continue;
            if (exclude_self && sender != nullptr && slot->owner == sender)
                continue;
            if (!slot->wildcard &&
                std::string_view(slot->name.data(), slot->name_len) != name_sv) {
                continue;
            }
            pending[pending_count++] = handle;
        }
    }

    deliver_event_snapshot(pending, pending_count, sender, exclude_self, name, normalized_payload);
    return VISE_OK;
}

void Core::deliver_event_snapshot(const std::array<vise_handle_t, event_capacity>& pending,
                                  std::size_t pending_count, Plugin* sender, bool exclude_self,
                                  vise_str_view_t name, vise_str_view_t payload_json) noexcept
{
    struct DepthGuard {
        std::size_t& depth;
        explicit DepthGuard(std::size_t& d) noexcept : depth(d) { ++depth; }
        ~DepthGuard() noexcept { --depth; }
    };

    DepthGuard guard(event_emit_depth_);
    for (std::size_t i = 0; i < pending_count; ++i) {
        Plugin* owner = nullptr;
        vise_event_fn callback = nullptr;
        void* user = nullptr;
        {
            std::scoped_lock lock(event_mutex_);
            const auto* slot = find_event_locked(pending[i]);
            if (!slot || !slot->owner)
                continue;
            if (exclude_self && sender != nullptr && slot->owner == sender)
                continue;
            if (slot->owner->state_.load(std::memory_order_acquire) != Plugin::State::running)
                continue;
            owner = slot->owner;
            callback = slot->callback;
            user = slot->user;
        }

        Plugin* prev_owner = active_callback_owner_;
        active_callback_owner_ = owner;
        ++owner->active_callback_depth_;
        EventInvokeContext invoke_ctx{callback, user, name, payload_json};
        const auto report = vise::core::invoke_guarded(invoke_event_thunk, &invoke_ctx);
        --owner->active_callback_depth_;
        active_callback_owner_ = prev_owner;

        if (report.faulted) {
            owner->last_fault_ = report;
            log_fault_message(sink_, log_context_, "plugin event faulted: ", report);
            owner->quarantine();
        } else if (owner->active_callback_depth_ == 0u &&
                   owner->state_.load(std::memory_order_acquire) ==
                       Plugin::State::stop_requested) {
            in_script_tick_ = false;
            {
                std::scoped_lock lock(event_mutex_);
                event_sync_allowed_ = false;
            }
            owner->stop();
            {
                std::scoped_lock lock(event_mutex_);
                event_sync_allowed_ = true;
            }
            in_script_tick_ = true;
        }
    }
}

void Core::drain_event_queue() noexcept
{
    std::vector<QueuedEvent> batch;
    {
        std::scoped_lock lock(event_mutex_);
        if (event_queue_.empty())
            return;
        batch.swap(event_queue_);
    }

    for (const auto& ev : batch) {
        std::array<vise_handle_t, event_capacity> pending{};
        std::size_t pending_count = 0;
        {
            std::scoped_lock lock(event_mutex_);
            if (event_emit_depth_ >= max_event_emit_depth)
                break;
            for (std::size_t i = 0; i < event_count_; ++i) {
                const auto handle = event_order_[i];
                const auto* slot = find_event_locked(handle);
                if (!slot || !slot->owner)
                    continue;
                if (ev.exclude_self && ev.sender != nullptr && slot->owner == ev.sender)
                    continue;
                if (!slot->wildcard &&
                    std::string_view(slot->name.data(), slot->name_len) != ev.name) {
                    continue;
                }
                pending[pending_count++] = handle;
            }
        }
        if (pending_count == 0u)
            continue;
        const vise_str_view_t name_view{ev.name.data(), ev.name.size()};
        const vise_str_view_t payload_view{
            ev.payload.empty() ? nullptr : ev.payload.data(),
            ev.payload.size(),
        };
        deliver_event_snapshot(pending, pending_count, ev.sender, ev.exclude_self, name_view,
                               payload_view);
    }
}

vise_status_t Core::add(Plugin& owner, vise_tick_fn callback, void* user,
                        vise_handle_t& handle) noexcept
{
    Slot* available = nullptr;
    for (auto& slot : slots_) {
        if (slot.owner == &owner && slot.callback == callback && slot.user == user)
            return VISE_ERR_ALREADY_REGISTERED;

        // Retire an exhausted slot instead of making an old handle valid again.
        if (!available && !slot.owner && slot.generation < std::numeric_limits<uint32_t>::max())
            available = &slot;
    }

    if (!available) {
        log_callback_limit("tick", tick_capacity);
        return VISE_ERR_OUT_OF_MEMORY;
    }

    const auto id = static_cast<uint32_t>(available - slots_.data() + 1);
    const auto generation = available->generation + 1;
    *available = Slot{};
    available->owner = &owner;
    available->callback = callback;
    available->user = user;
    available->generation = generation;
    handle = {id, generation};
    order_[count_++] = handle;
    return VISE_OK;
}

vise_status_t Core::add_ui(Plugin& owner, vise_str_view_t tab_name, vise_ui_fn callback,
                           void* user, vise_handle_t& handle) noexcept
{
    UiSlot* available = nullptr;
    for (auto& slot : ui_slots_) {
        if (slot.owner == &owner && slot.callback == callback && slot.user == user)
            return VISE_ERR_ALREADY_REGISTERED;

        // Retire an exhausted slot instead of making an old handle valid again.
        if (!available && !slot.owner && slot.generation < std::numeric_limits<uint32_t>::max())
            available = &slot;
    }

    if (!available) {
        log_callback_limit("ui", ui_capacity);
        return VISE_ERR_OUT_OF_MEMORY;
    }

    const auto index = static_cast<std::size_t>(available - ui_slots_.data());
    const auto id = static_cast<uint32_t>(tick_capacity + 1 + index);
    const auto generation = available->generation + 1;
    *available = UiSlot{};
    available->owner = &owner;
    available->callback = callback;
    available->user = user;
    available->generation = generation;
    std::copy_n(tab_name.data, tab_name.len, available->tab_name.data());
    available->tab_name_len = tab_name.len;
    handle = {id, generation};
    ui_order_[ui_count_++] = handle;
    return VISE_OK;
}

vise_status_t Core::dispatch(double dt_seconds) noexcept
{
    if (lifecycle_active_ || dispatching_)
        return VISE_ERR_UNAVAILABLE;

    drain_async_faults();

    dispatching_ = true;
    in_script_tick_ = true;
    {
        std::scoped_lock lock(event_mutex_);
        script_thread_id_ = std::this_thread::get_id();
        event_sync_allowed_ = true;
    }
    const auto pending = order_;
    const auto count = count_;
    for (std::size_t i = 0; i < count; ++i) {
        if (const auto* slot = find(pending[i])) {
            auto* owner = slot->owner;
            active_callback_owner_ = owner;
            ++owner->active_callback_depth_;
            TickInvokeContext invoke_ctx{slot->callback, slot->user, dt_seconds};
            const auto tick_start = std::chrono::steady_clock::now();
            const auto report = vise::core::invoke_guarded(invoke_tick_thunk, &invoke_ctx);
            const auto tick_end = std::chrono::steady_clock::now();
            const auto elapsed_us =
                std::chrono::duration_cast<std::chrono::microseconds>(tick_end - tick_start).count();
            // A disabled plugin returns immediately. A zero reading is that case
            // (or a clock that did not move) and must not take a budget slot.
            if (elapsed_us > 0) {
                char fallback[32]{};
                std::string_view scope;
                const vise_plugin_info_v1& info = owner->info_;
                if (info.name.data != nullptr && info.name.len > 0) {
                    scope = std::string_view(info.name.data, info.name.len);
                } else {
                    const int wrote = std::snprintf(fallback, sizeof(fallback), "plugin#%u",
                                                    pending[i].id);
                    if (wrote > 0) {
                        const auto n = static_cast<std::size_t>(wrote);
                        scope = std::string_view(fallback, n < sizeof(fallback) ? n : sizeof(fallback) - 1);
                    }
                }
                if (!scope.empty())
                    (void)perf_tracker_.record(scope, static_cast<std::uint64_t>(elapsed_us));
            }
            const double elapsed_ms =
                std::chrono::duration<double, std::milli>(tick_end - tick_start).count();
            if (auto* live_slot = find(pending[i]);
                live_slot != nullptr && std::isfinite(elapsed_ms) && elapsed_ms >= 0.0) {
                ++live_slot->perf_ticks;
                live_slot->perf_last_ms = elapsed_ms;
                live_slot->perf_total_ms += elapsed_ms;
                if (elapsed_ms > live_slot->perf_max_ms)
                    live_slot->perf_max_ms = elapsed_ms;
            }
            --owner->active_callback_depth_;
            active_callback_owner_ = nullptr;
            if (report.faulted) {
                owner->last_fault_ = report;
                log_fault_message(sink_, log_context_, "plugin tick faulted: ", report);
                owner->quarantine();
            } else if (owner->active_callback_depth_ == 0u &&
                       owner->state_ == Plugin::State::stop_requested) {
                in_script_tick_ = false;
                {
                    std::scoped_lock lock(event_mutex_);
                    event_sync_allowed_ = false;
                }
                owner->stop();
                {
                    std::scoped_lock lock(event_mutex_);
                    event_sync_allowed_ = true;
                }
                in_script_tick_ = true;
            }
        }
    }

    if (script_count_ > 0u) {
        const double fiber_dt = (std::isfinite(dt_seconds) && dt_seconds >= 0.0) ? dt_seconds : 0.0;
        in_fiber_tick_ = true;
        (void)fiber_scheduler_.tick(fiber_dt);
        in_fiber_tick_ = false;

        for (auto& slot : script_slots_) {
            if (!slot.owner)
                continue;
            if (slot.faulted) {
                auto* owner = slot.owner;
                const auto report = slot.fault_report;
                erase_script(slot, false);
                owner->last_fault_ = report;
                log_fault_message(sink_, log_context_, "plugin script fiber faulted: ", report);
                owner->quarantine();
            } else if (slot.finished) {
                erase_script(slot, false);
            }
        }

        if (!deferred_fiber_stops_.empty()) {
            auto stops = std::move(deferred_fiber_stops_);
            deferred_fiber_stops_.clear();
            in_script_tick_ = false;
            {
                std::scoped_lock lock(event_mutex_);
                event_sync_allowed_ = false;
            }
            for (Plugin* owner : stops) {
                if (owner &&
                    owner->state_.load(std::memory_order_acquire) == Plugin::State::stop_requested) {
                    owner->stop();
                }
            }
            {
                std::scoped_lock lock(event_mutex_);
                event_sync_allowed_ = true;
            }
            in_script_tick_ = true;
        }
    }

    drain_event_queue();
    {
        std::scoped_lock lock(event_mutex_);
        event_sync_allowed_ = false;
    }
    in_script_tick_ = false;
    dispatching_ = false;
    perf_tracker_.end_frame();
    return VISE_OK;
}

vise::PerfBudgetTracker::Snapshot Core::perf_budget() const
{
    return perf_tracker_.snapshot();
}

std::vector<Core::PluginTickPerf> Core::plugin_tick_perf() const
{
    std::vector<PluginTickPerf> out;
    out.reserve(count_);
    for (std::size_t i = 0; i < count_; ++i) {
        const auto handle = order_[i];
        if (handle.id == 0 || handle.id > slots_.size())
            continue;
        const auto& slot = slots_[handle.id - 1];
        if (!slot.owner || slot.generation != handle.generation)
            continue;
        PluginTickPerf item{};
        if (const auto* info = slot.owner->info(); info && info->name.data && info->name.len > 0)
            item.name.assign(info->name.data, info->name.len);
        else
            item.name = "plugin#" + std::to_string(handle.id);
        item.ticks = slot.perf_ticks;
        item.last_ms = slot.perf_last_ms;
        item.avg_ms =
            slot.perf_ticks > 0 ? (slot.perf_total_ms / static_cast<double>(slot.perf_ticks)) : 0.0;
        item.max_ms = slot.perf_max_ms;
        item.total_ms = slot.perf_total_ms;
        out.push_back(std::move(item));
    }
    return out;
}

void Core::reset_plugin_tick_perf() noexcept
{
    for (auto& slot : slots_) {
        slot.perf_ticks = 0;
        slot.perf_last_ms = 0.0;
        slot.perf_max_ms = 0.0;
        slot.perf_total_ms = 0.0;
    }
}

vise_status_t Core::dispatch_ui(UiTabObserver observer, void* observer_context) noexcept
{
    if (!overlay_enabled())
        return VISE_ERR_NOT_SUPPORTED;
    if (lifecycle_active_ || dispatching_)
        return VISE_ERR_UNAVAILABLE;

    dispatching_ = true;
    const auto pending = ui_order_;
    const auto count = ui_count_;
    for (std::size_t i = 0; i < count; ++i) {
        if (const auto* slot = find_ui(pending[i])) {
            auto* owner = slot->owner;
            active_callback_owner_ = owner;
            ++owner->active_callback_depth_;
            if (observer)
                observer(observer_context, {slot->tab_name.data(), slot->tab_name_len});
            UiInvokeContext invoke_ctx{slot->callback, slot->user};
            const auto report = vise::core::invoke_guarded(invoke_ui_thunk, &invoke_ctx);
            --owner->active_callback_depth_;
            active_callback_owner_ = nullptr;
            if (report.faulted) {
                owner->last_fault_ = report;
                log_fault_message(sink_, log_context_, "plugin ui faulted: ", report);
                owner->quarantine();
            } else if (owner->active_callback_depth_ == 0u &&
                       owner->state_ == Plugin::State::stop_requested) {
                owner->stop();
            }
        }
    }
    dispatching_ = false;
    return VISE_OK;
}

vise_status_t Core::dispatch_hud(const vise_draw_api_v1* draw,
                                  const HudCallbackScope* scope) noexcept
{
    if (!overlay_enabled())
        return VISE_ERR_NOT_SUPPORTED;
    if (!draw || draw->size < sizeof(vise_draw_api_v1))
        return VISE_ERR_INVALID_ARG;

    std::array<vise_handle_t, hud_capacity> pending{};
    std::size_t pending_count = 0;
    {
        std::scoped_lock lock(hud_mutex_);
        pending_count = hud_count_;
        for (std::size_t i = 0; i < pending_count; ++i)
            pending[i] = hud_order_[i];
    }

    for (std::size_t i = 0; i < pending_count; ++i) {
        Plugin* owner = nullptr;
        vise_hud_fn callback = nullptr;
        void* user = nullptr;
        {
            std::scoped_lock lock(hud_mutex_);
            const auto* slot = find_hud_locked(pending[i]);
            if (!slot || !slot->owner)
                continue;
            if (slot->owner->state_.load(std::memory_order_acquire) != Plugin::State::running)
                continue;
            owner = slot->owner;
            callback = slot->callback;
            user = slot->user;
            begin_async_callback(*owner);
        }

        {
            const AsyncFrameGuard frame(owner);
            const bool use_scope = scope != nullptr && scope->save != nullptr && scope->restore != nullptr;
            const uint64_t saved_clip = use_scope ? scope->save(scope->context) : 0u;
            HudInvokeContext invoke_ctx{callback, user, draw};
            const auto report = vise::core::invoke_guarded(invoke_hud_thunk, &invoke_ctx);
            if (use_scope)
                scope->restore(scope->context, saved_clip);
            if (report.faulted) {
                {
                    std::scoped_lock lock(hud_mutex_);
                    for (auto& slot : hud_slots_) {
                        if (slot.owner == owner)
                            erase_hud_locked(slot);
                    }
                }
                record_async_fault(owner, "plugin hud faulted: ", report);
            }
        }
        end_async_callback(*owner);
    }
    return VISE_OK;
}

vise_status_t Core::dispatch_key(uint32_t vk_code, bool down, uint32_t modifiers) noexcept
{
    std::array<vise_handle_t, key_capacity> pending{};
    std::size_t pending_count = 0;
    {
        std::scoped_lock lock(key_mutex_);
        pending_count = key_count_;
        for (std::size_t i = 0; i < pending_count; ++i)
            pending[i] = key_order_[i];
    }

    for (std::size_t i = 0; i < pending_count; ++i) {
        Plugin* owner = nullptr;
        vise_key_fn callback = nullptr;
        void* user = nullptr;
        {
            std::scoped_lock lock(key_mutex_);
            const auto* slot = find_key_locked(pending[i]);
            if (!slot || !slot->owner)
                continue;
            if (slot->owner->state_.load(std::memory_order_acquire) != Plugin::State::running)
                continue;
            owner = slot->owner;
            callback = slot->callback;
            user = slot->user;
            begin_async_callback(*owner);
        }

        {
            const AsyncFrameGuard frame(owner);
            KeyInvokeContext invoke_ctx{callback, user, vk_code, down ? 1 : 0, modifiers};
            const auto report = vise::core::invoke_guarded(invoke_key_thunk, &invoke_ctx);
            if (report.faulted) {
                {
                    std::scoped_lock lock(key_mutex_);
                    for (auto& slot : key_slots_) {
                        if (slot.owner == owner)
                            erase_key_locked(slot);
                    }
                }
                record_async_fault(owner, "plugin key faulted: ", report);
            }
        }
        end_async_callback(*owner);
    }
    return VISE_OK;
}

void Core::begin_async_callback(Plugin& owner) noexcept
{
    std::scoped_lock lock(async_inflight_mutex_);
    ++owner.async_inflight_;
}

void Core::end_async_callback(Plugin& owner) noexcept
{
    {
        std::scoped_lock lock(async_inflight_mutex_);
        --owner.async_inflight_;
    }
    async_inflight_cv_.notify_all();
}

void Core::drain_async_callbacks(Plugin& owner) noexcept
{
    {
        std::scoped_lock lock(hud_mutex_);
        for (auto& slot : hud_slots_) {
            if (slot.owner == &owner)
                erase_hud_locked(slot);
        }
    }
    {
        std::scoped_lock lock(key_mutex_);
        for (auto& slot : key_slots_) {
            if (slot.owner == &owner)
                erase_key_locked(slot);
        }
    }
    std::array<uint32_t, pause_capacity> removed_pause_rows{};
    std::size_t removed_pause_count = 0u;
    {
        std::scoped_lock lock(pause_mutex_);
        for (auto& slot : pause_slots_) {
            if (slot.owner == &owner) {
                const uint32_t row_id = erase_pause_locked(slot);
                if (row_id != 0u && removed_pause_count < removed_pause_rows.size())
                    removed_pause_rows[removed_pause_count++] = row_id;
            }
        }
    }
    remove_backend_rows(removed_pause_rows, removed_pause_count);
    // The game stops entering the plugin's detours before its shutdown runs.
    remove_hooks(owner);
    // A callback of this plugin running further up this thread's stack cannot finish first.
    const uint32_t own = own_async_frames(&owner);
    std::unique_lock lock(async_inflight_mutex_);
    async_inflight_cv_.wait(lock, [&] { return owner.async_inflight_ <= own; });
}

void Core::log(vise_log_level_t level, std::string_view message) const noexcept
{
    if (sink_)
        sink_(log_context_, level, {message.data(), message.size()});
}

Core::Plugin::Plugin(Core& core) noexcept
    : core_(core),
      api_{sizeof(vise_host_api_v1), VISE_ABI_MAJOR, VISE_ABI_MINOR, this,
           log, register_tick, unregister_tick, query, register_ui, unregister_ui,
           invoke_native, invoke_interface, resolve_native_name,
           is_menu_open, target_image,
           subscribe_event, unsubscribe_event, emit_event,
           register_script, unregister_script, script_wait,
           register_hud, unregister_hud, register_key, unregister_key,
           register_pause_entry, unregister_pause_entry,
           set_pause_page_active, return_to_pause_entry,
           register_hook, unregister_hook, read_log}
{
    core_.plugin_objects_.fetch_add(1u, std::memory_order_acq_rel);
}

Core::Plugin::~Plugin()
{
    stop();
    core_.plugin_objects_.fetch_sub(1u, std::memory_order_acq_rel);
}

vise_status_t Core::Plugin::start(vise_plugin_entry_fn entry,
                                  vise_plugin_shutdown_fn shutdown) noexcept
{
    const auto record_failure = [this](StartFailure failure, vise_status_t status) noexcept {
        start_diagnostic_ = StartDiagnostic{};
        start_diagnostic_.failure = failure;
        start_diagnostic_.status = status;
        start_diagnostic_.host_abi_major = api_.abi_major;
        start_diagnostic_.host_abi_minor = api_.abi_minor;
        return status;
    };

    if (!entry)
        return record_failure(StartFailure::missing_entry, VISE_ERR_INVALID_ARG);
    if (state_ != State::stopped)
        return record_failure(StartFailure::already_started, VISE_ERR_ALREADY_REGISTERED);
    if (core_.lifecycle_active_ || core_.dispatching_)
        return record_failure(StartFailure::host_busy, VISE_ERR_UNAVAILABLE);

    state_ = State::starting;
    core_.lifecycle_active_ = true;
    info_ = {};
    last_fault_ = {};
    StartInvokeContext invoke_ctx{entry, &api_, &info_, VISE_ERR_INTERNAL};
    const auto fault_report = vise::core::invoke_guarded(invoke_start_thunk, &invoke_ctx);
    if (fault_report.faulted) {
        last_fault_ = fault_report;
        StartDiagnostic diagnostic{};
        diagnostic.failure = StartFailure::plugin_faulted;
        diagnostic.status = VISE_ERR_INTERNAL;
        diagnostic.host_abi_major = api_.abi_major;
        diagnostic.host_abi_minor = api_.abi_minor;
        diagnostic.fault = fault_report;
        start_diagnostic_ = diagnostic;
        log_fault_message(core_.sink_, core_.log_context_, "plugin init faulted: ", fault_report);
        finish(nullptr);
        core_.lifecycle_active_ = false;
        return VISE_ERR_INTERNAL;
    }
    const auto status = invoke_ctx.status;

    constexpr auto abi_header_size =
        static_cast<uint32_t>(offsetof(vise_plugin_info_v1, name));
    StartDiagnostic diagnostic{};
    diagnostic.host_abi_major = api_.abi_major;
    diagnostic.host_abi_minor = api_.abi_minor;
    diagnostic.reported_info_size = info_.size;
    if (info_.size >= abi_header_size) {
        diagnostic.has_reported_abi = true;
        diagnostic.reported_abi_major = info_.abi_major;
        diagnostic.reported_abi_minor = info_.abi_minor;
    }

    if (status != VISE_OK) {
        diagnostic.status = status;
        diagnostic.failure = status == VISE_ERR_ABI_MISMATCH
                                 ? StartFailure::plugin_rejected_host_abi
                                 : StartFailure::init_failed;
        start_diagnostic_ = diagnostic;
        finish(nullptr);
        core_.lifecycle_active_ = false;
        return status;
    }

    const auto valid_view = [](vise_str_view_t view) { return view.data || view.len == 0; };
    auto metadata_status = VISE_OK;
    if (info_.size < abi_header_size) {
        metadata_status = VISE_ERR_ABI_MISMATCH;
        diagnostic.failure = StartFailure::info_size_too_small;
    } else if (info_.abi_major != api_.abi_major) {
        metadata_status = VISE_ERR_ABI_MISMATCH;
        diagnostic.failure = StartFailure::abi_major_mismatch;
    } else if (info_.size < sizeof(info_)) {
        metadata_status = VISE_ERR_ABI_MISMATCH;
        diagnostic.failure = StartFailure::info_size_too_small;
    } else if (info_.abi_minor > api_.abi_minor) {
        metadata_status = VISE_ERR_ABI_MISMATCH;
        diagnostic.failure = StartFailure::abi_minor_too_new;
    } else if (!valid_view(info_.name) || !valid_view(info_.version) || !valid_view(info_.author)) {
        metadata_status = VISE_ERR_INVALID_ARG;
        diagnostic.failure = StartFailure::invalid_metadata_view;
    }
    if (metadata_status != VISE_OK) {
        diagnostic.status = metadata_status;
        start_diagnostic_ = diagnostic;
        finish(shutdown);
        core_.lifecycle_active_ = false;
        return metadata_status;
    }

    diagnostic.status = VISE_OK;
    diagnostic.failure = StartFailure::none;
    start_diagnostic_ = diagnostic;
    shutdown_ = shutdown;
    state_ = State::running;
    core_.lifecycle_active_ = false;
    return VISE_OK;
}

void Core::Plugin::stop() noexcept
{
    if (state_ != State::running && state_ != State::stop_requested)
        return;
    if (active_callback_depth_ > 0u || core_.active_callback_owner_ == this ||
        core_.in_fiber_tick_) {
        state_ = State::stop_requested;
        if (core_.in_fiber_tick_) {
            try {
                core_.deferred_fiber_stops_.push_back(this);
            } catch (...) {
            }
        }
        return;
    }

    const bool prior = std::exchange(core_.lifecycle_active_, true);
    finish(std::exchange(shutdown_, nullptr));
    core_.lifecycle_active_ = prior;
}

void Core::Plugin::finish(vise_plugin_shutdown_fn shutdown) noexcept
{
    state_ = State::stopping;
    // HUD/key callbacks run off the tick thread: let them return before shutdown frees their state.
    core_.drain_async_callbacks(*this);
    if (shutdown) {
        ShutdownInvokeContext invoke_ctx{shutdown, &api_};
        const auto report = vise::core::invoke_guarded(invoke_shutdown_thunk, &invoke_ctx);
        if (report.faulted) {
            last_fault_ = report;
            log_fault_message(core_.sink_, core_.log_context_, "plugin shutdown faulted: ", report);
        }
    }
    core_.clear(*this);
    info_ = {};
    state_ = State::stopped;
}

void Core::Plugin::quarantine() noexcept
{
    if (state_ == State::stopped)
        return;

    shutdown_ = nullptr;
    const bool prior = std::exchange(core_.lifecycle_active_, true);
    finish(nullptr);
    core_.lifecycle_active_ = prior;
}

const vise_plugin_info_v1* Core::Plugin::info() const noexcept
{
    return state_ == State::running ? &info_ : nullptr;
}

const Core::StartDiagnostic& Core::Plugin::start_diagnostic() const noexcept
{
    return start_diagnostic_;
}

const vise::core::FaultReport& Core::Plugin::last_fault() const noexcept
{
    return last_fault_;
}

bool Core::Plugin::faulted() const noexcept
{
    return last_fault_.faulted;
}

bool Core::Plugin::used_hooks() const noexcept
{
    return used_hooks_.load(std::memory_order_acquire);
}

void VISE_CALL Core::Plugin::log(void* ctx, vise_log_level_t level, vise_str_view_t message) noexcept
{
    if (!ctx)
        return;
    if (!message.data)
        message.len = 0u;
    const auto& plugin = *static_cast<Plugin*>(ctx);
    if (plugin.state_ != State::stopped && plugin.core_.sink_)
        plugin.core_.sink_(plugin.core_.log_context_, level, message);
}

vise_status_t VISE_CALL Core::Plugin::register_tick(void* ctx, vise_tick_fn callback, void* user,
                                                    vise_handle_t* out) noexcept
{
    if (!out)
        return VISE_ERR_INVALID_ARG;
    *out = {};
    if (!ctx || !callback)
        return VISE_ERR_INVALID_ARG;

    auto& plugin = *static_cast<Plugin*>(ctx);
    if (plugin.state_ != State::starting && plugin.state_ != State::running)
        return VISE_ERR_UNAVAILABLE;
    return plugin.core_.add(plugin, callback, user, *out);
}

vise_status_t VISE_CALL Core::Plugin::unregister_tick(void* ctx, vise_handle_t handle) noexcept
{
    if (!ctx)
        return VISE_ERR_INVALID_ARG;
    auto& plugin = *static_cast<Plugin*>(ctx);
    if (plugin.state_ == State::stopped)
        return VISE_ERR_NOT_FOUND;
    auto* slot = plugin.core_.find(handle);
    if (!slot || slot->owner != &plugin)
        return VISE_ERR_NOT_FOUND;

    plugin.core_.erase(*slot);
    return VISE_OK;
}

vise_status_t VISE_CALL Core::Plugin::query(void* ctx, vise_str_view_t name, int32_t* out) noexcept
{
    if (!ctx || !out || (!name.data && name.len))
        return VISE_ERR_INVALID_ARG;
    const auto& plugin = *static_cast<Plugin*>(ctx);
    const bool active = plugin.state_ == State::starting || plugin.state_ == State::running;
    const std::string_view capability =
        name.data ? std::string_view(name.data, name.len) : std::string_view{};
#if defined(_WIN32) || defined(__linux__)
    constexpr bool fibers_supported = true;
#else
    constexpr bool fibers_supported = false;
#endif
    *out = active && (capability == "script_tick" ||
                      capability == "events" ||
                      capability == "keyboard" ||
                      (fibers_supported && capability == "fibers") ||
                      (plugin.core_.overlay_enabled() &&
                       (capability == "overlay" || capability == "overlay_draw")) ||
                      (plugin.core_.native_registry_ != nullptr && capability == "natives") ||
                      (plugin.core_.has_target_image() && capability == "target_image") ||
                      (plugin.core_.pause_menu_enabled() && capability == "pause_menu") ||
                      (plugin.core_.hooks_enabled() && capability == "hooks") ||
                      (plugin.core_.log_history() != nullptr && capability == "log_read"));
    return VISE_OK;
}

vise_status_t VISE_CALL Core::Plugin::read_log(void* ctx, uint64_t after_sequence,
                                               vise_log_line_fn callback, void* user,
                                               uint64_t* out_last_sequence) noexcept
{
    if (out_last_sequence)
        *out_last_sequence = after_sequence;
    if (!ctx || !callback)
        return VISE_ERR_INVALID_ARG;
    const auto& plugin = *static_cast<Plugin*>(ctx);
    if (plugin.state_ == State::stopped)
        return VISE_ERR_UNAVAILABLE;
    const auto* history = plugin.core_.log_history();
    if (!history)
        return VISE_ERR_UNAVAILABLE;
    const uint64_t last = history->read(after_sequence, callback, user);
    if (out_last_sequence)
        *out_last_sequence = last;
    return VISE_OK;
}

vise_status_t VISE_CALL Core::Plugin::register_ui(void* ctx, vise_str_view_t tab_name,
                                                  vise_ui_fn callback, void* user,
                                                  vise_handle_t* out) noexcept
{
    if (out)
        *out = {};
    if (!ctx)
        return VISE_ERR_INVALID_ARG;

    auto& plugin = *static_cast<Plugin*>(ctx);
    if (plugin.state_ == State::stopped)
        return VISE_ERR_UNAVAILABLE;
    if (!plugin.core_.overlay_enabled())
        return VISE_ERR_NOT_SUPPORTED;
    if (!out || !callback || !tab_name.data || tab_name.len == 0 ||
        tab_name.len > max_ui_tab_name)
        return VISE_ERR_INVALID_ARG;
    if (plugin.state_ != State::starting && plugin.state_ != State::running)
        return VISE_ERR_UNAVAILABLE;
    return plugin.core_.add_ui(plugin, tab_name, callback, user, *out);
}

vise_status_t VISE_CALL Core::Plugin::unregister_ui(void* ctx, vise_handle_t handle) noexcept
{
    if (!ctx)
        return VISE_ERR_INVALID_ARG;
    auto& plugin = *static_cast<Plugin*>(ctx);
    if (plugin.state_ == State::stopped)
        return VISE_ERR_NOT_FOUND;
    auto* slot = plugin.core_.find_ui(handle);
    if (!slot || slot->owner != &plugin)
        return plugin.core_.overlay_enabled() ? VISE_ERR_NOT_FOUND : VISE_ERR_NOT_SUPPORTED;

    plugin.core_.erase_ui(*slot);
    return VISE_OK;
}

namespace {

vise_status_t validate_native_call_ctx(const vise_native_ctx_v1* call_ctx) noexcept
{
    if (!call_ctx)
        return VISE_ERR_INVALID_ARG;
    if (call_ctx->size < sizeof(vise_native_ctx_v1))
        return VISE_ERR_INVALID_ARG;
    if (call_ctx->arg_count > VISE_NATIVE_MAX_ARGS)
        return VISE_ERR_INVALID_ARG;
    if (call_ctx->flags != 0u)
        return VISE_ERR_INVALID_ARG;
    return VISE_OK;
}

} // namespace

vise_status_t VISE_CALL Core::Plugin::invoke_native(void* ctx, uint64_t native_hash,
                                                    vise_native_ctx_v1* call_ctx) noexcept
{
    if (!ctx)
        return VISE_ERR_INVALID_ARG;
    if (const auto status = validate_native_call_ctx(call_ctx); status != VISE_OK)
        return status;
    if (native_hash == 0u)
        return VISE_ERR_INVALID_ARG;

    auto& plugin = *static_cast<Plugin*>(ctx);
    if (plugin.state_ != State::running || !plugin.core_.in_script_tick_ ||
        !plugin.core_.native_registry_) {
        return VISE_ERR_UNAVAILABLE;
    }

    vise::core::NativeCallContext internal{};
    internal.arg_count = call_ctx->arg_count;
    for (uint32_t i = 0; i < call_ctx->arg_count; ++i)
        internal.args[i] = call_ctx->args[i];

    const vise_status_t status = plugin.core_.native_registry_->invoke(native_hash, internal);
    call_ctx->return_count =
        internal.return_count <= VISE_NATIVE_MAX_RETURNS ? internal.return_count : VISE_NATIVE_MAX_RETURNS;
    for (uint32_t i = 0; i < call_ctx->return_count; ++i)
        call_ctx->returns[i] = internal.returns[i];
    for (uint32_t i = call_ctx->return_count; i < VISE_NATIVE_MAX_RETURNS; ++i)
        call_ctx->returns[i] = 0u;
    return status;
}

vise_status_t VISE_CALL Core::Plugin::invoke_interface(void* ctx, uint32_t type_id,
                                                       uint32_t method_slot,
                                                       vise_native_ctx_v1* call_ctx) noexcept
{
    if (!ctx)
        return VISE_ERR_INVALID_ARG;
    if (const auto status = validate_native_call_ctx(call_ctx); status != VISE_OK)
        return status;
    if (type_id == 0u)
        return VISE_ERR_INVALID_ARG;

    auto& plugin = *static_cast<Plugin*>(ctx);
    if (plugin.state_ != State::running || !plugin.core_.in_script_tick_ ||
        !plugin.core_.native_registry_) {
        return VISE_ERR_UNAVAILABLE;
    }

    vise::core::NativeCallContext internal{};
    internal.arg_count = call_ctx->arg_count;
    for (uint32_t i = 0; i < call_ctx->arg_count; ++i)
        internal.args[i] = call_ctx->args[i];

    const vise_status_t status =
        plugin.core_.native_registry_->invoke_interface({type_id, method_slot}, internal);
    call_ctx->return_count =
        internal.return_count <= VISE_NATIVE_MAX_RETURNS ? internal.return_count : VISE_NATIVE_MAX_RETURNS;
    for (uint32_t i = 0; i < call_ctx->return_count; ++i)
        call_ctx->returns[i] = internal.returns[i];
    for (uint32_t i = call_ctx->return_count; i < VISE_NATIVE_MAX_RETURNS; ++i)
        call_ctx->returns[i] = 0u;
    return status;
}

vise_status_t VISE_CALL Core::Plugin::resolve_native_name(void* ctx, vise_str_view_t name,
                                                          uint64_t* out_hash) noexcept
{
    if (!out_hash)
        return VISE_ERR_INVALID_ARG;
    *out_hash = 0u;
    if (!ctx || !name.data || name.len == 0u)
        return VISE_ERR_INVALID_ARG;

    auto& plugin = *static_cast<Plugin*>(ctx);
    if ((plugin.state_ != State::starting && plugin.state_ != State::running) ||
        !plugin.core_.native_registry_) {
        return VISE_ERR_UNAVAILABLE;
    }

    const auto found =
        plugin.core_.native_registry_->find_hash_by_name(std::string_view(name.data, name.len));
    if (!found.has_value())
        return VISE_ERR_NOT_FOUND;

    *out_hash = *found;
    return VISE_OK;
}

vise_status_t VISE_CALL Core::Plugin::is_menu_open(void* ctx, int32_t* out_open) noexcept
{
    if (!out_open)
        return VISE_ERR_INVALID_ARG;
    *out_open = 0;
    if (!ctx)
        return VISE_ERR_INVALID_ARG;

    const auto& plugin = *static_cast<const Plugin*>(ctx);
    if (plugin.state_ != State::starting && plugin.state_ != State::running)
        return VISE_ERR_UNAVAILABLE;

    *out_open = plugin.core_.menu_open() ? 1 : 0;
    return VISE_OK;
}

vise_status_t VISE_CALL Core::Plugin::target_image(void* ctx,
                                                   vise_target_image_info_v1* out_info) noexcept
{
    if (!ctx || !out_info || out_info->size < sizeof(vise_target_image_info_v1))
        return VISE_ERR_INVALID_ARG;

    const auto& plugin = *static_cast<const Plugin*>(ctx);
    if ((plugin.state_ != State::starting && plugin.state_ != State::running) ||
        !plugin.core_.has_target_image()) {
        return VISE_ERR_UNAVAILABLE;
    }

    out_info->size = sizeof(vise_target_image_info_v1);
    out_info->coff_timestamp = plugin.core_.target_coff_timestamp_;
    out_info->base_address = plugin.core_.target_base_address_;
    out_info->image_size = plugin.core_.target_image_size_;
    out_info->build = {
        plugin.core_.target_build_len_ > 0u ? plugin.core_.target_build_.data() : nullptr,
        plugin.core_.target_build_len_,
    };
    return VISE_OK;
}

vise_status_t VISE_CALL Core::Plugin::subscribe_event(void* ctx, vise_str_view_t name,
                                                      vise_event_fn callback, void* user,
                                                      vise_handle_t* out) noexcept
{
    if (!out)
        return VISE_ERR_INVALID_ARG;
    *out = {};
    if (!ctx || !callback || !valid_event_name(name, true))
        return VISE_ERR_INVALID_ARG;

    auto& plugin = *static_cast<Plugin*>(ctx);
    const auto st = plugin.state_.load(std::memory_order_acquire);
    if (st != State::starting && st != State::running)
        return VISE_ERR_UNAVAILABLE;
    return plugin.core_.add_event(plugin, name, callback, user, *out);
}

vise_status_t VISE_CALL Core::Plugin::unsubscribe_event(void* ctx, vise_handle_t handle) noexcept
{
    if (!ctx)
        return VISE_ERR_INVALID_ARG;
    auto& plugin = *static_cast<Plugin*>(ctx);
    if (plugin.state_.load(std::memory_order_acquire) == State::stopped)
        return VISE_ERR_NOT_FOUND;

    std::scoped_lock lock(plugin.core_.event_mutex_);
    auto* slot = plugin.core_.find_event_locked(handle);
    if (!slot || slot->owner != &plugin)
        return VISE_ERR_NOT_FOUND;

    plugin.core_.erase_event_locked(*slot);
    return VISE_OK;
}

vise_status_t VISE_CALL Core::Plugin::emit_event(void* ctx, vise_str_view_t name,
                                                 vise_str_view_t payload_json,
                                                 uint32_t flags) noexcept
{
    if (!ctx)
        return VISE_ERR_INVALID_ARG;
    auto& plugin = *static_cast<Plugin*>(ctx);
    return plugin.core_.emit_event_impl(&plugin, name, payload_json, flags);
}

vise_status_t VISE_CALL Core::Plugin::register_script(void* ctx, vise_script_fn callback,
                                                      void* user, vise_handle_t* out) noexcept
{
    if (!out)
        return VISE_ERR_INVALID_ARG;
    *out = {};
    if (!ctx || !callback)
        return VISE_ERR_INVALID_ARG;

    auto& plugin = *static_cast<Plugin*>(ctx);
    const auto st = plugin.state_.load(std::memory_order_acquire);
    if (st != State::starting && st != State::running)
        return VISE_ERR_UNAVAILABLE;
    return plugin.core_.add_script(plugin, callback, user, *out);
}

vise_status_t VISE_CALL Core::Plugin::unregister_script(void* ctx, vise_handle_t handle) noexcept
{
    if (!ctx)
        return VISE_ERR_INVALID_ARG;
    auto& plugin = *static_cast<Plugin*>(ctx);
    if (plugin.state_.load(std::memory_order_acquire) == State::stopped)
        return VISE_ERR_NOT_FOUND;

    auto* slot = plugin.core_.find_script(handle);
    if (!slot || slot->owner != &plugin)
        return VISE_ERR_NOT_FOUND;

    plugin.core_.erase_script(*slot, true);
    return VISE_OK;
}

vise_status_t VISE_CALL Core::Plugin::script_wait(void* ctx, double ms) noexcept
{
    if (!ctx)
        return VISE_ERR_INVALID_ARG;
    const auto& plugin = *static_cast<const Plugin*>(ctx);
    if (plugin.state_.load(std::memory_order_acquire) != State::running ||
        !plugin.core_.in_fiber_tick_) {
        return VISE_ERR_UNAVAILABLE;
    }
    return vise::core::FiberScheduler::yield_ms(ms);
}

vise_status_t VISE_CALL Core::Plugin::register_hud(void* ctx, vise_hud_fn callback, void* user,
                                                   vise_handle_t* out) noexcept
{
    if (out)
        *out = {};
    if (!ctx)
        return VISE_ERR_INVALID_ARG;

    auto& plugin = *static_cast<Plugin*>(ctx);
    const auto st = plugin.state_.load(std::memory_order_acquire);
    if (st == State::stopped)
        return VISE_ERR_UNAVAILABLE;
    if (!plugin.core_.overlay_enabled())
        return VISE_ERR_NOT_SUPPORTED;
    if (!out || !callback)
        return VISE_ERR_INVALID_ARG;
    if (st != State::starting && st != State::running)
        return VISE_ERR_UNAVAILABLE;
    return plugin.core_.add_hud(plugin, callback, user, *out);
}

vise_status_t VISE_CALL Core::Plugin::unregister_hud(void* ctx, vise_handle_t handle) noexcept
{
    if (!ctx)
        return VISE_ERR_INVALID_ARG;
    auto& plugin = *static_cast<Plugin*>(ctx);
    if (plugin.state_.load(std::memory_order_acquire) == State::stopped)
        return VISE_ERR_NOT_FOUND;
    std::scoped_lock lock(plugin.core_.hud_mutex_);
    auto* slot = plugin.core_.find_hud_locked(handle);
    if (!slot || slot->owner != &plugin)
        return plugin.core_.overlay_enabled() ? VISE_ERR_NOT_FOUND : VISE_ERR_NOT_SUPPORTED;

    plugin.core_.erase_hud_locked(*slot);
    return VISE_OK;
}

vise_status_t VISE_CALL Core::Plugin::register_key(void* ctx, vise_key_fn callback, void* user,
                                                   vise_handle_t* out) noexcept
{
    if (!out)
        return VISE_ERR_INVALID_ARG;
    *out = {};
    if (!ctx || !callback)
        return VISE_ERR_INVALID_ARG;

    auto& plugin = *static_cast<Plugin*>(ctx);
    const auto st = plugin.state_.load(std::memory_order_acquire);
    if (st != State::starting && st != State::running)
        return VISE_ERR_UNAVAILABLE;
    return plugin.core_.add_key(plugin, callback, user, *out);
}

vise_status_t VISE_CALL Core::Plugin::unregister_key(void* ctx, vise_handle_t handle) noexcept
{
    if (!ctx)
        return VISE_ERR_INVALID_ARG;
    auto& plugin = *static_cast<Plugin*>(ctx);
    if (plugin.state_.load(std::memory_order_acquire) == State::stopped)
        return VISE_ERR_NOT_FOUND;

    std::scoped_lock lock(plugin.core_.key_mutex_);
    auto* slot = plugin.core_.find_key_locked(handle);
    if (!slot || slot->owner != &plugin)
        return VISE_ERR_NOT_FOUND;

    plugin.core_.erase_key_locked(*slot);
    return VISE_OK;
}

vise_status_t VISE_CALL Core::Plugin::register_pause_entry(
    void* ctx, const vise_pause_entry_desc_v1* desc, vise_handle_t* out) noexcept
{
    if (out)
        *out = {};
    if (!ctx || !desc || !out)
        return VISE_ERR_INVALID_ARG;
    constexpr uint32_t allowed_flags =
        static_cast<uint32_t>(VISE_PAUSE_ENTRY_FLAG_TOP_LEVEL) |
        static_cast<uint32_t>(VISE_PAUSE_ENTRY_FLAG_BUNDLED);
    if (desc->size < VISE_PAUSE_ENTRY_DESC_V15_SIZE ||
        (desc->flags & ~allowed_flags) != 0u ||
        (desc->flags & allowed_flags) == allowed_flags ||
        !desc->on_select || !valid_pause_label(desc->label))
        return VISE_ERR_INVALID_ARG;
    if (desc->size >= VISE_PAUSE_ENTRY_DESC_ICON_SIZE) {
        if (desc->icon_kind > VISE_PAUSE_ICON_KEY ||
            (desc->icon_kind == VISE_PAUSE_ICON_STOCK && desc->icon_index > 6u))
            return VISE_ERR_INVALID_ARG;
        if (desc->icon_kind == VISE_PAUSE_ICON_NONE || desc->icon_kind == VISE_PAUSE_ICON_KEY)
            return VISE_ERR_NOT_SUPPORTED;
    }

    auto& plugin = *static_cast<Plugin*>(ctx);
    const auto st = plugin.state_.load(std::memory_order_acquire);
    if (st != State::starting && st != State::running)
        return VISE_ERR_UNAVAILABLE;
    return plugin.core_.add_pause_entry(plugin, *desc, *out);
}

vise_status_t VISE_CALL Core::Plugin::unregister_pause_entry(
    void* ctx, vise_handle_t handle) noexcept
{
    if (!ctx)
        return VISE_ERR_INVALID_ARG;
    auto& plugin = *static_cast<Plugin*>(ctx);
    if (plugin.state_.load(std::memory_order_acquire) == State::stopped)
        return VISE_ERR_NOT_FOUND;
    return plugin.core_.remove_pause_entry(plugin, handle);
}

vise_status_t VISE_CALL Core::Plugin::set_pause_page_active(
    void* ctx, vise_handle_t handle, int32_t active) noexcept
{
    if (!ctx)
        return VISE_ERR_INVALID_ARG;
    auto& plugin = *static_cast<Plugin*>(ctx);
    const auto st = plugin.state_.load(std::memory_order_acquire);
    if (st != State::starting && st != State::running)
        return VISE_ERR_UNAVAILABLE;
    return plugin.core_.update_pause_page_state(plugin, handle, active != 0, false);
}

vise_status_t VISE_CALL Core::Plugin::return_to_pause_entry(
    void* ctx, vise_handle_t handle) noexcept
{
    if (!ctx)
        return VISE_ERR_INVALID_ARG;
    auto& plugin = *static_cast<Plugin*>(ctx);
    const auto st = plugin.state_.load(std::memory_order_acquire);
    if (st != State::starting && st != State::running)
        return VISE_ERR_UNAVAILABLE;
    return plugin.core_.update_pause_page_state(plugin, handle, false, true);
}

vise_status_t VISE_CALL Core::Plugin::register_hook(void* ctx, const vise_hook_desc_v1* desc,
                                                    vise_handle_t* out) noexcept
{
    if (out)
        *out = {};
    if (!ctx || !desc || !out)
        return VISE_ERR_INVALID_ARG;
    if (desc->size < sizeof(vise_hook_desc_v1) || desc->flags != 0u || desc->reserved != 0u ||
        !desc->detour || desc->expected_len > VISE_HOOK_MAX_EXPECTED_BYTES ||
        (desc->expected_len != 0u && !desc->expected))
        return VISE_ERR_INVALID_ARG;

    auto& plugin = *static_cast<Plugin*>(ctx);
    const auto st = plugin.state_.load(std::memory_order_acquire);
    if (st != State::starting && st != State::running)
        return VISE_ERR_UNAVAILABLE;
    return plugin.core_.add_hook(plugin, *desc, *out);
}

vise_status_t VISE_CALL Core::Plugin::unregister_hook(void* ctx, vise_handle_t handle) noexcept
{
    if (!ctx)
        return VISE_ERR_INVALID_ARG;
    auto& plugin = *static_cast<Plugin*>(ctx);
    // A detour may call this after the plugin stopped, when the core can be gone.
    if (plugin.state_.load(std::memory_order_acquire) == State::stopped)
        return VISE_ERR_NOT_FOUND;
    return plugin.core_.remove_hook(plugin, handle);
}

} // namespace vise::offline
