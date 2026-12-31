#include <vise/object_spawn.hpp>

#include <bit>
#include <cmath>
#include <cstddef>
#include <cstdint>

namespace vise::core {
namespace {

constexpr uint64_t kCreateObjectNoOffsetHash = 0xB5D931480F975EE7ull;

using GameNativeHandler = void (VISE_OBJSPAWN_GAME_CALL *)(ObjectSpawnCall*);

constexpr std::size_t kMaxArgs = 32u;
// World coordinate bounds verified from the game's spawn validator (0x04C217D0).
constexpr float kSpawnCoordLimitXY = 32768.0f;
constexpr float kSpawnCoordLimitZ = 2700.0f;

float pos_x(uint64_t lo) noexcept
{
    return std::bit_cast<float>(static_cast<uint32_t>(lo));
}

float pos_y(uint64_t lo) noexcept
{
    return std::bit_cast<float>(static_cast<uint32_t>(lo >> 32u));
}

float pos_z(uint64_t hi) noexcept
{
    return std::bit_cast<float>(static_cast<uint32_t>(hi));
}

struct HandlerCall {
    GameNativeHandler handler = nullptr;
    ObjectSpawnCall ctx{};
};

void call_handler_thunk(void* user)
{
    auto& call = *static_cast<HandlerCall*>(user);
    call.handler(&call.ctx);
}

struct PinCall {
    void (VISE_OBJSPAWN_GAME_CALL *fn)(void*, void*) = nullptr;
    void* holder = nullptr;
    void* task = nullptr;
};

void pin_thunk(void* user)
{
    auto& call = *static_cast<PinCall*>(user);
    call.fn(call.holder, call.task);
}

bool pin_task_guarded(ObjectSpawnNative& native, ObjectSpawnNative::Holder& holder,
                      std::size_t holder_index, uintptr_t owner, void* task) noexcept
{
    if (!native.pin_task || !task)
        return true;
    PinCall call{native.pin_task, holder.words.data(), task};
    const FaultReport report = invoke_guarded(pin_thunk, &call);
    if (report.faulted) {
        if (native.on_fault)
            native.on_fault("pin_task", reinterpret_cast<const void*>(native.pin_task), report);
        return false;
    }
    if (native.unpin_task && owner != 0u) {
        if (!holder.words[0])
            return false;
        holder.collector = owner;
        if (holder_index < native.holders.size())
            native.live_mask |= (uint32_t{1} << static_cast<uint32_t>(holder_index));
        native.pending.fetch_add(1u, std::memory_order_release);
    }
    return true;
}

bool model_is_hot(const ObjectSpawnNative& native, uint64_t model) noexcept
{
    for (const uint64_t cached : native.hot_models) {
        if (cached == model)
            return true;
    }
    return false;
}

void remember_model(ObjectSpawnNative& native, uint64_t model) noexcept
{
    native.hot_models[native.hot_cursor % native.hot_models.size()] = model;
    native.hot_cursor = static_cast<uint8_t>((native.hot_cursor + 1u) % native.hot_models.size());
}

void forget_model(ObjectSpawnNative& native, uint64_t model) noexcept
{
    for (uint64_t& cached : native.hot_models) {
        if (cached == model)
            cached = 0u;
    }
}

ObjectSpawnNative::Holder* claim_holder(ObjectSpawnNative& native, uintptr_t owner) noexcept
{
    const std::size_t count = native.holders.size();
    for (std::size_t step = 0u; step < count; ++step) {
        const std::size_t idx = (static_cast<std::size_t>(native.holder_hint) + step) % count;
        if (native.holders[idx].words[0] == 0u) {
            native.holder_hint = static_cast<uint8_t>((idx + 1u) % count);
            return &native.holders[idx];
        }
    }
    if (owner != 0u)
        return nullptr;
    for (std::size_t step = 0u; step < count; ++step) {
        const std::size_t idx = (static_cast<std::size_t>(native.holder_hint) + step) % count;
        if (native.holders[idx].collector == 0u) {
            native.live_mask &= ~(uint32_t{1} << static_cast<uint32_t>(idx));
            native.holders[idx] = {};
            native.holder_hint = static_cast<uint8_t>((idx + 1u) % count);
            return &native.holders[idx];
        }
    }
    return nullptr;
}

bool call_handler(const ObjectSpawnNative& native, const char* step, void* handler,
                  uint64_t* args, uint32_t count, uint64_t* result) noexcept
{
    if (!handler || count > kMaxArgs || (count > 0u && !args))
        return false;
    alignas(32) uint64_t arg_cells[kMaxArgs]{};
    alignas(32) uint64_t result_cells[16]{};
    for (uint32_t i = 0u; i < count && i < kMaxArgs; ++i)
        arg_cells[i] = args[i];

    HandlerCall call{
        reinterpret_cast<GameNativeHandler>(handler),
        ObjectSpawnCall{arg_cells, result_cells, static_cast<int32_t>(count), 0},
    };
    const FaultReport report = invoke_guarded(call_handler_thunk, &call);
    if (report.faulted) {
        if (native.on_fault)
            native.on_fault(step, handler, report);
        return false;
    }
    if (result)
        *result = result_cells[0];
    return true;
}

bool ensure_model_requested(ObjectSpawnNative& native, uint64_t model) noexcept
{
    uint64_t request_args[1]{model};
    if (native.game.has_model_loaded) {
        uint64_t loaded = 0u;
        if (!call_handler(native, "has_model_loaded", native.game.has_model_loaded,
                          request_args, 1u, &loaded)) {
            native.disabled.store(true, std::memory_order_release);
            return false;
        }
        if ((loaded & 0xFFu) != 0u) {
            forget_model(native, model);
            return true;
        }
    }
    if (model_is_hot(native, model))
        return true;
    if (!call_handler(native, "request_model", native.game.request_model,
                      request_args, 1u, nullptr)) {
        native.disabled.store(true, std::memory_order_release);
        return false;
    }
    remember_model(native, model);
    return true;
}

void collect_object_tasks_with_owner(ObjectSpawnNative& native, uintptr_t owner) noexcept
{
    if (!owner || !native.finished || !native.unpin_task)
        return;
    uint32_t mask = native.live_mask;
    while (mask != 0u) {
        const unsigned bit = static_cast<unsigned>(std::countr_zero(mask));
        mask &= mask - 1u;
        if (bit >= native.holders.size())
            break;
        auto& holder = native.holders[bit];
        if (holder.collector != owner || !native.finished(owner, holder.words[0]))
            continue;
        // The title's holder destructor takes the thread lock, reads the GC
        // flag and releases the handle through the collector's own table.
        PinCall call{native.unpin_task, holder.words.data(), nullptr};
        const auto report = invoke_guarded(pin_thunk, &call);
        native.live_mask &= ~(uint32_t{1} << bit);
        if (report.faulted) {
            // A fault after release is ambiguous. Never free that handle twice.
            holder.collector = 0u;
            native.pending.fetch_sub(1u, std::memory_order_release);
            native.disabled.store(true, std::memory_order_release);
            if (native.on_fault)
                native.on_fault("unpin_task", reinterpret_cast<const void*>(native.unpin_task),
                                report);
            return;
        }
        holder = {};
        native.pending.fetch_sub(1u, std::memory_order_release);
    }
}

void note_spawn_result(ObjectSpawnNative& native, NativeCallContext& ctx, bool queued) noexcept
{
    const uint64_t id = object_spawn_open_ticket(
        native, queued ? ObjectSpawnTicketState::pending : ObjectSpawnTicketState::failed);
    ctx.set_return_i32(queued ? 1 : 0);
    ctx.set_return_u64(id, 1u);
}

void ensure_object_poll_registered(ObjectSpawnNative& native) noexcept
{
    if (native.poll_registered || native.natives == nullptr)
        return;
    try {
        const vise_status_t status = register_object_spawn_poll(*native.natives, native);
        if (status == VISE_OK || status == VISE_ERR_ALREADY_REGISTERED)
            native.poll_registered = true;
    } catch (...) {
    }
}

} // namespace

ObjectSpawnTicket* find_ticket(ObjectSpawnNative& native, uint64_t request_id) noexcept
{
    if (request_id == 0u)
        return nullptr;
    for (auto& ticket : native.tickets) {
        if (ticket.id == request_id && ticket.state != ObjectSpawnTicketState::empty)
            return &ticket;
    }
    return nullptr;
}

const ObjectSpawnTicket* find_ticket(const ObjectSpawnNative& native, uint64_t request_id) noexcept
{
    if (request_id == 0u)
        return nullptr;
    for (const auto& ticket : native.tickets) {
        if (ticket.id == request_id && ticket.state != ObjectSpawnTicketState::empty)
            return &ticket;
    }
    return nullptr;
}

uint64_t object_spawn_open_ticket(ObjectSpawnNative& native, ObjectSpawnTicketState state) noexcept
{
    uint64_t id = native.ticket_clock + 1u;
    if (id == 0u)
        id = 1u;
    native.ticket_clock = id;
    ObjectSpawnTicket& slot = native.tickets[native.ticket_cursor % object_spawn_ticket_capacity];
    slot.id = id;
    slot.handle = 0u;
    slot.state = state;
    native.ticket_cursor =
        (native.ticket_cursor + 1u) % static_cast<uint32_t>(object_spawn_ticket_capacity);
    native.last_request_id = id;
    return id;
}

bool object_spawn_resolve_ticket(ObjectSpawnNative& native, uint64_t request_id,
                                 uint32_t handle) noexcept
{
    ObjectSpawnTicket* const ticket = find_ticket(native, request_id);
    if (!ticket)
        return false;
    if (handle == 0u) {
        ticket->handle = 0u;
        ticket->state = ObjectSpawnTicketState::failed;
        return true;
    }
    ticket->handle = handle;
    ticket->state = ObjectSpawnTicketState::ready;
    return true;
}

bool object_spawn_fail_ticket(ObjectSpawnNative& native, uint64_t request_id) noexcept
{
    ObjectSpawnTicket* const ticket = find_ticket(native, request_id);
    if (!ticket)
        return false;
    ticket->handle = 0u;
    ticket->state = ObjectSpawnTicketState::failed;
    return true;
}

uint32_t object_spawn_poll_handle(const ObjectSpawnNative& native, uint64_t request_id) noexcept
{
    const ObjectSpawnTicket* const ticket = find_ticket(native, request_id);
    if (!ticket || ticket->state != ObjectSpawnTicketState::ready)
        return 0u;
    return ticket->handle;
}

ObjectSpawnTicketState object_spawn_ticket_state(const ObjectSpawnNative& native,
                                                 uint64_t request_id) noexcept
{
    const ObjectSpawnTicket* const ticket = find_ticket(native, request_id);
    return ticket ? ticket->state : ObjectSpawnTicketState::empty;
}

vise_status_t object_spawn_poll_native(void* user, NativeCallContext& ctx) noexcept
{
    auto* const native = static_cast<ObjectSpawnNative*>(user);
    if (!native)
        return VISE_ERR_INTERNAL;
    if (ctx.arg_count < 1u)
        return VISE_ERR_INVALID_ARG;
    ctx.set_return_u64(object_spawn_poll_handle(*native, ctx.arg_u64(0)));
    return VISE_OK;
}

vise_status_t register_object_spawn_poll(NativeRegistry& registry, ObjectSpawnNative& native)
{
    if (registry.contains(object_spawn_poll_native_hash)) {
        native.poll_registered = true;
        return VISE_ERR_ALREADY_REGISTERED;
    }
    const vise_status_t status = registry.register_native(object_spawn_poll_native_hash,
                                                          &object_spawn_poll_native, &native,
                                                          object_spawn_poll_native_name);
    if (status == VISE_OK)
        native.poll_registered = true;
    return status;
}

void collect_object_tasks(ObjectSpawnNative& native) noexcept
{
    if (!native.pending.load(std::memory_order_acquire) || !native.thread_ready ||
        !native.thread_ready() || !native.collector || !native.finished || !native.unpin_task)
        return;
    collect_object_tasks_with_owner(native, native.collector());
}

vise_status_t object_spawn_native(void* user, NativeCallContext& ctx) noexcept
{
    auto* const native_ptr = static_cast<ObjectSpawnNative*>(user);
    if (!native_ptr)
        return VISE_ERR_INTERNAL;
    auto& native = *native_ptr;
    ensure_object_poll_registered(native);
    if (native.disabled.load(std::memory_order_acquire))
        return VISE_ERR_UNAVAILABLE;
    if (!native.thread_ready || !native.thread_ready())
        return VISE_ERR_UNAVAILABLE;
    const bool use_dispatcher_path =
        (native.natives != nullptr && native.find_object_task_token != nullptr);
    if (!native.game.request_model || (!use_dispatcher_path && !native.game.create_object))
        return VISE_ERR_INTERNAL;
    if (ctx.arg_count < object_spawn_native_min_args)
        return VISE_ERR_INVALID_ARG;

    const uint64_t model = ctx.arg_u64(0);
    const uint64_t pos_lo = ctx.arg_u64(1);
    const uint64_t pos_hi = ctx.arg_u64(2);
    const bool dynamic = (ctx.arg_count >= 4u) ? (ctx.arg_u64(3) != 0u) : true;
    const float x = pos_x(pos_lo);
    const float y = pos_y(pos_lo);
    const float z = pos_z(pos_hi);
    if (model == 0u || !std::isfinite(x) || !std::isfinite(y) || !std::isfinite(z))
        return VISE_ERR_INVALID_ARG;

    // The game's validator refuses these coordinates, so report the refusal
    // without submitting a call the game would ignore.
    if (std::fabs(x) >= kSpawnCoordLimitXY || std::fabs(y) >= kSpawnCoordLimitXY ||
        std::fabs(z) >= kSpawnCoordLimitZ) {
        ctx.set_return_i32(0);
        return VISE_OK;
    }

    if (native.unpin_task && (!native.finished || !native.pin_task))
        return VISE_ERR_UNAVAILABLE;
    const auto owner = native.collector ? native.collector() : 0u;
    if (owner != 0u && native.pending.load(std::memory_order_acquire) != 0u)
        collect_object_tasks_with_owner(native, owner);
    if (native.stopping.load(std::memory_order_acquire) ||
        native.disabled.load(std::memory_order_acquire))
        return VISE_ERR_UNAVAILABLE;
    // Collector discovery can span script visits on an unresolved TLS slot.
    // Wait for a tracked holder before submitting a production async task.
    if (use_dispatcher_path && native.collector && native.unpin_task && owner == 0u) {
        ctx.set_return_i32(0);
        return VISE_OK;
    }

    // Refuse the request before dispatch if every holder is still in use
    // (when collector tracking is active); if collector lookup fell back to 0,
    // recycle the oldest untracked holder so spawns remain available.
    ObjectSpawnNative::Holder* free_holder = claim_holder(native, owner);
    if (!free_holder) {
        ctx.set_return_i32(0);
        return VISE_OK;
    }
    const std::size_t holder_index =
        static_cast<std::size_t>(free_holder - native.holders.data());

    if (!ensure_model_requested(native, model))
        return VISE_ERR_INTERNAL;

    // Production path: go through the game's native dispatcher with
    // OBJECT::CREATE_OBJECT_NO_OFFSET (11 cells) and the current script
    // program's object task token.
    if (use_dispatcher_path) {
        const uint32_t token = native.find_object_task_token();
        if (token == 0u) {
            // No task token means the dispatcher cannot bind the spawn; refuse
            // it instead of submitting a call that corrupts the script heap.
            ctx.set_return_i32(0);
            return VISE_OK;
        }
        NativeCallContext inner{};
        inner.push_u64(model);
        inner.push_u64(pos_lo);
        inner.push_u64(pos_hi);
        inner.push_u64(0u);                  // bRegisterAsNetworkObject = false
        inner.push_u64(1u);                  // bScriptHostObject = true
        inner.push_u64(0u);                  // mandatory unread padding
        inner.push_u64(dynamic ? 1u : 0u);   // bDynamic
        inner.push_u64(0u);                  // bForceToBeObject = false
        inner.push_u64(0u);                  // flags = 0
        inner.push_u64(0u);                  // owner/callback = 0
        inner.push_u64(static_cast<uint64_t>(token)); // kScriptObjectTaskTypeHash
        const vise_status_t status =
            native.natives->invoke(kCreateObjectNoOffsetHash, inner);
        if (status != VISE_OK) {
            ctx.set_return_i32(0);
            return VISE_OK;
        }
        const uint64_t task = inner.return_count != 0u ? inner.returns[0] : 0u;
        if (task >= 0x10000u &&
            !pin_task_guarded(native, *free_holder, holder_index, owner,
                              reinterpret_cast<void*>(static_cast<uintptr_t>(task)))) {
            native.disabled.store(true, std::memory_order_release);
            return VISE_ERR_INTERNAL;
        }
        note_spawn_result(native, ctx, task != 0u);
        return VISE_OK;
    }

    // Direct handler fallback (used by offline unit tests without a dispatcher):
    // OBJECT::CREATE_OBJECT_NO_OFFSET (11 cells).
    uint64_t create_args[11]{};
    create_args[0] = model;
    create_args[1] = pos_lo;
    create_args[2] = pos_hi;
    create_args[3] = 0u;                // bRegisterAsNetworkObject
    create_args[4] = 1u;                // bScriptHostObject
    create_args[5] = 0u;                // unread padding
    create_args[6] = dynamic ? 1u : 0u; // bDynamic
    create_args[7] = 0u;                // bForceToBeObject
    create_args[8] = 0u;                // flags
    create_args[9] = 0u;                // owner/callback
    create_args[10] = 0u;               // script task token

    uint64_t task = 0u;
    if (!call_handler(native, "create_object", native.game.create_object,
                      create_args, 11u, &task)) {
        native.disabled.store(true, std::memory_order_release);
        return VISE_ERR_INTERNAL;
    }
    if (task != 0u &&
        !pin_task_guarded(native, *free_holder, holder_index, owner,
                          reinterpret_cast<void*>(static_cast<uintptr_t>(task)))) {
        native.disabled.store(true, std::memory_order_release);
        return VISE_ERR_INTERNAL;
    }

    note_spawn_result(native, ctx, task != 0u);
    return VISE_OK;
}

} // namespace vise::core
