#include <vise/ped_spawn.hpp>

#include <bit>
#include <cmath>
#include <cstddef>
#include <cstdint>
#include <cstring>

namespace vise::core {
namespace {

constexpr uint64_t kCreatePedOutfitVariantHash = 0x84FAC91ED5FE7B56ull;

using GameNativeHandler = void (VISE_GAME_CALL *)(PedSpawnCall*);

constexpr std::size_t kMaxArgs = 32u;
// PED::_CREATE_PED_OUTFIT rejects |x| or |y| at or beyond this bound.
constexpr float kSpawnCoordLimit = 32768.0f;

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
    PedSpawnCall ctx{};
};

void call_handler_thunk(void* user)
{
    auto& call = *static_cast<HandlerCall*>(user);
    call.handler(&call.ctx);
}

struct PinCall {
    void (VISE_GAME_CALL *fn)(void*, void*) = nullptr;
    void* holder = nullptr;
    void* task = nullptr;
};

void pin_thunk(void* user)
{
    auto& call = *static_cast<PinCall*>(user);
    call.fn(call.holder, call.task);
}

bool pin_task_guarded(PedSpawnNative& native, PedSpawnNative::Holder& holder,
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

bool model_is_hot(const PedSpawnNative& native, uint64_t model) noexcept
{
    for (const uint64_t cached : native.hot_models) {
        if (cached == model)
            return true;
    }
    return false;
}

void remember_model(PedSpawnNative& native, uint64_t model) noexcept
{
    native.hot_models[native.hot_cursor % native.hot_models.size()] = model;
    native.hot_cursor = static_cast<uint8_t>((native.hot_cursor + 1u) % native.hot_models.size());
}

void forget_model(PedSpawnNative& native, uint64_t model) noexcept
{
    for (uint64_t& cached : native.hot_models) {
        if (cached == model)
            cached = 0u;
    }
}

PedSpawnNative::Holder* claim_holder(PedSpawnNative& native, uintptr_t owner) noexcept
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

bool call_handler(const PedSpawnNative& native, const char* step, void* handler,
                  uint64_t* args, uint32_t count, uint64_t* result) noexcept
{
    if (!handler || count > kMaxArgs || (count > 0u && !args))
        return false;
    alignas(32) uint64_t arg_cells[kMaxArgs]{};
    alignas(32) uint64_t result_cells[16]{};
    for (uint32_t i = 0u; i < count; ++i)
        arg_cells[i] = args[i];

    HandlerCall call{
        reinterpret_cast<GameNativeHandler>(handler),
        PedSpawnCall{arg_cells, result_cells, static_cast<int32_t>(count), 0},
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

bool ensure_model_requested(PedSpawnNative& native, uint64_t model) noexcept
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
            // Model is already resident (e.g. caller preloaded it): skip REQUEST_MODEL
            // so we never contend on the game's streaming queue, and clear any pending
            // hot_models entry so a later unload + unpreloaded spawn still re-requests.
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

void collect_ped_tasks_with_owner(PedSpawnNative& native, uintptr_t owner) noexcept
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
                native.on_fault("unpin_task", reinterpret_cast<const void*>(native.unpin_task), report);
            return;
        }
        holder = {};
        native.pending.fetch_sub(1u, std::memory_order_release);
    }
}

void note_spawn_result(PedSpawnNative& native, NativeCallContext& ctx, bool queued) noexcept
{
    const uint64_t id = ped_spawn_open_ticket(
        native, queued ? PedSpawnTicketState::pending : PedSpawnTicketState::failed);
    ctx.set_return_i32(queued ? 1 : 0);
    ctx.set_return_u64(id, 1u);
}

void ensure_ped_poll_registered(PedSpawnNative& native) noexcept
{
    if (native.poll_registered || native.natives == nullptr)
        return;
    try {
        const vise_status_t status = register_ped_spawn_poll(*native.natives, native);
        if (status == VISE_OK || status == VISE_ERR_ALREADY_REGISTERED)
            native.poll_registered = true;
    } catch (...) {
        // The spawn itself does not depend on the poll native being listed.
    }
}

} // namespace

int32_t decode_title_tls_load(const uint8_t* load, uintptr_t at, uintptr_t& out_thunk) noexcept
{
    out_thunk = 0u;
    if (!load)
        return -1;
    constexpr uint8_t original[title_tls_load_size]{0x65, 0x48, 0x8B, 0x04, 0x25, 0x58, 0x00, 0x00, 0x00};
    if (std::memcmp(load, original, sizeof(original)) == 0)
        return 0;
    if (load[0] != 0xE8 || load[5] != 0x0F || load[6] != 0x1F || load[7] != 0x40 || load[8] != 0x00)
        return -1;
    int32_t rel = 0;
    std::memcpy(&rel, load + 1, sizeof(rel));
    out_thunk = at + 5u + static_cast<uintptr_t>(static_cast<intptr_t>(rel));
    return 1;
}

int32_t decode_title_tls_thunk(const uint8_t* thunk) noexcept
{
    if (!thunk)
        return -1;
    constexpr uint8_t head[12]{0x65, 0x48, 0x8B, 0x04, 0x25, 0x58, 0x00, 0x00, 0x00, 0x48, 0x8D, 0x80};
    if (std::memcmp(thunk, head, sizeof(head)) != 0 || thunk[16] != 0xC3)
        return -1;
    uint32_t disp = 0u;
    std::memcpy(&disp, thunk + sizeof(head), sizeof(disp));
    if (disp % 8u != 0u || disp / 8u >= 128u)
        return -1;
    return static_cast<int32_t>(disp / 8u);
}

int32_t classify_title_tls_load(const uint8_t* load, uintptr_t at,
                                const uint8_t* thunk_bytes) noexcept
{
    if (!load)
        return kTitleTlsUnread;
    uintptr_t thunk = 0u;
    // Address 0 is not a thunk. Anything that is not a real redirect keeps the
    // PE `_tls_index`.
    if (decode_title_tls_load(load, at, thunk) != 1 || thunk == 0u)
        return kTitleTlsNotRedirect;
    // The call was rewritten, but the thunk page was not readable yet. The
    // caller must look again; treating that as "not a redirect" would keep
    // the zeroed PE index and refuse every later spawn.
    if (!thunk_bytes)
        return kTitleTlsUnread;
    const int32_t slot = decode_title_tls_thunk(thunk_bytes);
    return slot >= 0 ? slot : kTitleTlsNotRedirect;
}

PedSpawnTicket* find_ticket(PedSpawnNative& native, uint64_t request_id) noexcept
{
    if (request_id == 0u)
        return nullptr;
    for (auto& ticket : native.tickets) {
        if (ticket.id == request_id && ticket.state != PedSpawnTicketState::empty)
            return &ticket;
    }
    return nullptr;
}

const PedSpawnTicket* find_ticket(const PedSpawnNative& native, uint64_t request_id) noexcept
{
    if (request_id == 0u)
        return nullptr;
    for (const auto& ticket : native.tickets) {
        if (ticket.id == request_id && ticket.state != PedSpawnTicketState::empty)
            return &ticket;
    }
    return nullptr;
}

uint64_t ped_spawn_open_ticket(PedSpawnNative& native, PedSpawnTicketState state) noexcept
{
    uint64_t id = native.ticket_clock + 1u;
    if (id == 0u)
        id = 1u;
    native.ticket_clock = id;
    PedSpawnTicket& slot = native.tickets[native.ticket_cursor % ped_spawn_ticket_capacity];
    slot.id = id;
    slot.handle = 0u;
    slot.state = state;
    native.ticket_cursor =
        (native.ticket_cursor + 1u) % static_cast<uint32_t>(ped_spawn_ticket_capacity);
    native.last_request_id = id;
    return id;
}

bool ped_spawn_resolve_ticket(PedSpawnNative& native, uint64_t request_id,
                              uint32_t handle) noexcept
{
    PedSpawnTicket* const ticket = find_ticket(native, request_id);
    if (!ticket || ticket->state == PedSpawnTicketState::empty)
        return false;
    if (handle == 0u) {
        ticket->handle = 0u;
        ticket->state = PedSpawnTicketState::failed;
        return true;
    }
    ticket->handle = handle;
    ticket->state = PedSpawnTicketState::ready;
    return true;
}

bool ped_spawn_fail_ticket(PedSpawnNative& native, uint64_t request_id) noexcept
{
    PedSpawnTicket* const ticket = find_ticket(native, request_id);
    if (!ticket)
        return false;
    ticket->handle = 0u;
    ticket->state = PedSpawnTicketState::failed;
    return true;
}

uint32_t ped_spawn_poll_handle(const PedSpawnNative& native, uint64_t request_id) noexcept
{
    const PedSpawnTicket* const ticket = find_ticket(native, request_id);
    if (!ticket || ticket->state != PedSpawnTicketState::ready)
        return 0u;
    return ticket->handle;
}

PedSpawnTicketState ped_spawn_ticket_state(const PedSpawnNative& native,
                                           uint64_t request_id) noexcept
{
    const PedSpawnTicket* const ticket = find_ticket(native, request_id);
    return ticket ? ticket->state : PedSpawnTicketState::empty;
}

vise_status_t ped_spawn_poll_native(void* user, NativeCallContext& ctx) noexcept
{
    auto* const native = static_cast<PedSpawnNative*>(user);
    if (!native)
        return VISE_ERR_INTERNAL;
    if (ctx.arg_count < 1u)
        return VISE_ERR_INVALID_ARG;
    ctx.set_return_u64(ped_spawn_poll_handle(*native, ctx.arg_u64(0)));
    return VISE_OK;
}

vise_status_t register_ped_spawn_poll(NativeRegistry& registry, PedSpawnNative& native)
{
    if (registry.contains(ped_spawn_poll_native_hash)) {
        native.poll_registered = true;
        return VISE_ERR_ALREADY_REGISTERED;
    }
    const vise_status_t status = registry.register_native(
        ped_spawn_poll_native_hash, &ped_spawn_poll_native, &native, ped_spawn_poll_native_name);
    if (status == VISE_OK)
        native.poll_registered = true;
    return status;
}

void collect_ped_tasks(PedSpawnNative& native) noexcept
{
    if (!native.pending.load(std::memory_order_acquire) || !native.thread_ready ||
        !native.thread_ready() || !native.collector || !native.finished || !native.unpin_task)
        return;
    collect_ped_tasks_with_owner(native, native.collector());
}

vise_status_t ped_spawn_native(void* user, NativeCallContext& ctx) noexcept
{
    auto* const native_ptr = static_cast<PedSpawnNative*>(user);
    if (!native_ptr)
        return VISE_ERR_INTERNAL;
    auto& native = *native_ptr;
    ensure_ped_poll_registered(native);
    if (native.disabled.load(std::memory_order_acquire))
        return VISE_ERR_UNAVAILABLE;
    if (!native.thread_ready || !native.thread_ready())
        return VISE_ERR_UNAVAILABLE;
    const bool use_variant_path =
        (native.natives != nullptr && native.find_ped_task_token != nullptr);
    if (!native.game.request_model || (!use_variant_path && !native.game.create_ped))
        return VISE_ERR_INTERNAL;
    if (ctx.arg_count < ped_spawn_native_args)
        return VISE_ERR_INVALID_ARG;

    uint64_t model = ctx.arg_u64(0);
    const uint64_t pos_lo = ctx.arg_u64(1);
    const uint64_t pos_hi = ctx.arg_u64(2);
    const float heading = ctx.arg_f32(3);
    const float x = pos_x(pos_lo);
    const float y = pos_y(pos_lo);
    const float z = pos_z(pos_hi);
    if (model == 0u || !std::isfinite(x) || !std::isfinite(y) ||
        !std::isfinite(z) || !std::isfinite(heading)) {
        return VISE_ERR_INVALID_ARG;
    }
    // The game's validator refuses these coordinates, so report the refusal
    // without submitting a call the game would ignore.
    if (std::fabs(x) >= kSpawnCoordLimit || std::fabs(y) >= kSpawnCoordLimit) {
        ctx.set_return_i32(0);
        return VISE_OK;
    }

    if (native.interceptor) {
        SpawnRequest req{};
        req.kind = SpawnKind::ped;
        req.source = SpawnSource::vise_native;
        req.model_hash = model;
        req.x = x;
        req.y = y;
        req.z = z;
        req.heading = heading;
        const SpawnDecision decision = native.interceptor->evaluate(req);
        if (decision.action == SpawnAction::block) {
            ctx.set_return_i32(0);
            return VISE_OK;
        }
        if (decision.action == SpawnAction::replace && decision.model_hash != 0u) {
            model = decision.model_hash;
        }
    }

    if (native.unpin_task && (!native.finished || !native.pin_task))
        return VISE_ERR_UNAVAILABLE;
    const auto owner = native.collector ? native.collector() : 0u;
    if (owner != 0u && native.pending.load(std::memory_order_acquire) != 0u)
        collect_ped_tasks_with_owner(native, owner);
    if (native.stopping.load(std::memory_order_acquire) || native.disabled.load(std::memory_order_acquire))
        return VISE_ERR_UNAVAILABLE;
    // Collector discovery can span script visits on an unresolved TLS slot.
    // Wait for a tracked holder before submitting a production async task.
    if (use_variant_path && native.collector && native.unpin_task && owner == 0u) {
        ctx.set_return_i32(0);
        return VISE_OK;
    }
    // Refuse the request before dispatch if every holder is still in use
    // (when collector tracking is active); if collector lookup fell back to 0,
    // recycle the oldest untracked holder so spawns remain available.
    // The hint makes a free slot O(1) until the table is actually full.
    PedSpawnNative::Holder* free_holder = claim_holder(native, owner);
    if (!free_holder) {
        ctx.set_return_i32(0);
        return VISE_OK;
    }
    const std::size_t holder_index =
        static_cast<std::size_t>(free_holder - native.holders.data());

    // Suppress nested game-hook evaluation while submitting the already-evaluated spawn.
    SpawnInterceptor::ScopedBypass game_hook_bypass;

    uint32_t token = 0u;
    if (use_variant_path) {
        token = native.find_ped_task_token();
        if (token == 0u) {
            // No task token means the dispatcher cannot bind the spawn; refuse
            // it before streaming the model or touching the script heap.
            ctx.set_return_i32(0);
            return VISE_OK;
        }
    }

    // Skip STREAMING::REQUEST_MODEL when the model is already loaded (or
    // recently requested while streaming) to avoid streaming-lock stalls.
    if (!ensure_model_requested(native, model))
        return VISE_ERR_INTERNAL;

    // Production path: go through the game's native dispatcher with the variant
    // native and the current script program's ped task token. The direct
    // handler below is kept for the offline tests; it returns a small task
    // handle, not the pinned task object the variant returns.
    if (use_variant_path) {
        NativeCallContext inner{};
        inner.push_u64(model);
        inner.push_u64(pos_lo);
        inner.push_u64(pos_hi);
        inner.push_f32(heading);
        inner.push_u64(1u);
        inner.push_u64(0u);
        inner.push_u64(1u);
        inner.push_u64(0u);
        inner.push_u64(0u);
        inner.push_u64(static_cast<uint64_t>(static_cast<uint32_t>(-15793149)));
        inner.push_u64(1u);
        inner.push_u64(0u);
        inner.push_u64(0u);
        inner.push_u64(static_cast<uint64_t>(token));
        const vise_status_t status =
            native.natives->invoke(kCreatePedOutfitVariantHash, inner);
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

    // PED::_CREATE_PED_OUTFIT (13 cells), the same call vise-menu's async
    // spawner makes. The padded cell and the zero resource id are required.
    uint64_t create_args[13]{};
    create_args[0] = model;
    create_args[1] = pos_lo;
    create_args[2] = pos_hi;
    create_args[3] = static_cast<uint64_t>(
        std::bit_cast<uint32_t>(heading));
    create_args[4] = 0u; // bRegisterAsNetworkObject
    create_args[5] = 0u; // bScriptHostPed
    create_args[6] = 0u; // unread padding
    create_args[7] = 0u; // outfit spec, low
    create_args[8] = 0u; // outfit spec, high
    create_args[9] = 1u; // apply ground height offset
    create_args[10] = 0u; // optional meta tags
    create_args[11] = 0u; // callback handle
    create_args[12] = 0u; // script resource id: 0, never -1

    uint64_t task = 0u;
    if (!call_handler(native, "create_ped", native.game.create_ped,
                      create_args, 13u, &task)) {
        native.disabled.store(true, std::memory_order_release);
        return VISE_ERR_INTERNAL;
    }
    // The task object must stay reachable until the game finishes the spawn;
    // dropping it was the crash (the collector freed it under the async
    // spawn). Pin it like the title's own menu does.
    if (task != 0u && !pin_task_guarded(native, *free_holder, holder_index, owner,
                                        reinterpret_cast<void*>(static_cast<uintptr_t>(task)))) {
        native.disabled.store(true, std::memory_order_release);
        return VISE_ERR_INTERNAL;
    }

    // _CREATE_PED_OUTFIT returns its u64 async task handle; zero means no
    // request was queued, which the header reports as 0. The second return
    // cell is the request id either way.
    note_spawn_result(native, ctx, task != 0u);
    return VISE_OK;
}

} // namespace vise::core
