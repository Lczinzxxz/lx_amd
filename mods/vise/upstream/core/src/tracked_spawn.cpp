#include <vise/tracked_spawn.hpp>

#include <bit>
#include <cmath>
#include <cstddef>
#include <cstdint>

namespace vise::core {
namespace {

constexpr uint64_t kCreatePedOutfitVariantHash = 0x84FAC91ED5FE7B56ull;
constexpr uint64_t kCreateVehicleFromSetupAsyncHash = 0xE964952958DEF7B3ull;
constexpr uint64_t kCreateObjectNoOffsetHash = 0xB5D931480F975EE7ull;

constexpr float kSpawnCoordLimitXY = 32768.0f;
constexpr float kSpawnCoordLimitZ = 2700.0f;

using GameNativeHandler = void (VISE_GAME_CALL *)(TrackedSpawnCall*);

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
    TrackedSpawnCall ctx{};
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

struct CleanupCall {
    bool (*fn)(TrackedSpawnKind, uint64_t, uint64_t, uint64_t, uint32_t) = nullptr;
    TrackedSpawnKind kind = TrackedSpawnKind::unknown;
    uint64_t handle_lo = 0u;
    uint64_t handle_hi = 0u;
    uint64_t owner_id = 0u;
    uint32_t request_id = 0u;
    bool result = false;
};

void cleanup_thunk(void* user)
{
    auto& call = *static_cast<CleanupCall*>(user);
    call.result = call.fn(call.kind, call.handle_lo, call.handle_hi, call.owner_id, call.request_id);
}

uint64_t effective_world_epoch(const TrackedSpawnNative& native) noexcept
{
    return native.current_world_epoch ? native.current_world_epoch() : native.world_epoch;
}

uint64_t effective_owner_id(const TrackedSpawnNative& native) noexcept
{
    return native.current_owner ? native.current_owner() : 0u;
}

TrackedSpawnRecoveryRecord* find_recovery_record_mut(TrackedSpawnNative& native, uint32_t id) noexcept
{
    if (id == 0u)
        return nullptr;
    for (auto& rec : native.recovery_log) {
        if (rec.active && rec.request_id == id)
            return &rec;
    }
    return nullptr;
}

const TrackedSpawnRecoveryRecord* find_recovery_record(const TrackedSpawnNative& native,
                                                       uint32_t id) noexcept
{
    if (id == 0u)
        return nullptr;
    for (const auto& rec : native.recovery_log) {
        if (rec.active && rec.request_id == id)
            return &rec;
    }
    return nullptr;
}

void record_recovery(TrackedSpawnNative& native, TrackedSpawnRecoveryRecord rec) noexcept
{
    rec.active = true;
    if (rec.request_id != 0u) {
        if (auto* const existing = find_recovery_record_mut(native, rec.request_id)) {
            *existing = rec;
            return;
        }
    }
    const std::size_t cap = native.recovery_log.size();
    std::size_t chosen = native.recovery_cursor % cap;
    for (std::size_t step = 0u; step < cap; ++step) {
        const std::size_t candidate = (native.recovery_cursor + step) % cap;
        const auto& cur = native.recovery_log[candidate];
        if (!cur.active || cur.disposition != TrackedSpawnDisposition::unresolved) {
            chosen = candidate;
            break;
        }
    }
    native.recovery_log[chosen] = rec;
    native.recovery_cursor = (chosen + 1u) % cap;
}

TrackedSpawnRecoveryRecord make_recovery_from_slot(const TrackedSpawnNative::Slot& slot,
                                                   uint64_t handle_lo,
                                                   uint64_t handle_hi,
                                                   bool unpin_faulted) noexcept
{
    TrackedSpawnRecoveryRecord rec{};
    rec.request_id = slot.origin_id != 0u ? slot.origin_id : slot.id;
    rec.kind = slot.kind;
    rec.owner_id = slot.owner_id;
    rec.model_hash = slot.model_hash;
    rec.world_epoch = slot.world_epoch;
    rec.handle_lo = handle_lo;
    rec.handle_hi = handle_hi;
    rec.timed_out = slot.timed_out;
    rec.unpin_faulted = unpin_faulted || slot.unpin_faulted;
    rec.active = true;
    return rec;
}

TrackedSpawnDisposition dispatch_cancelled_entity_cleanup(TrackedSpawnNative& native,
                                                          TrackedSpawnRecoveryRecord rec) noexcept
{
    if (rec.handle_lo == 0u && rec.handle_hi == 0u) {
        rec.disposition = TrackedSpawnDisposition::failed;
        record_recovery(native, rec);
        return TrackedSpawnDisposition::failed;
    }
    if (rec.world_epoch != effective_world_epoch(native)) {
        rec.disposition = TrackedSpawnDisposition::stale_world;
        record_recovery(native, rec);
        return TrackedSpawnDisposition::stale_world;
    }
    if (!native.cleanup_entity) {
        rec.disposition = TrackedSpawnDisposition::unresolved;
        record_recovery(native, rec);
        return TrackedSpawnDisposition::unresolved;
    }
    CleanupCall call{
        native.cleanup_entity,
        rec.kind,
        rec.handle_lo,
        rec.handle_hi,
        rec.owner_id,
        rec.request_id,
        false,
    };
    const FaultReport report = invoke_guarded(cleanup_thunk, &call);
    if (report.faulted) {
        if (native.on_fault) {
            native.on_fault("cleanup_entity",
                            reinterpret_cast<const void*>(native.cleanup_entity), report);
        }
        rec.disposition = TrackedSpawnDisposition::unresolved;
        record_recovery(native, rec);
        return TrackedSpawnDisposition::unresolved;
    }
    rec.disposition = call.result ? TrackedSpawnDisposition::cleaned_up
                                  : TrackedSpawnDisposition::unresolved;
    record_recovery(native, rec);
    return rec.disposition;
}

void drain_deferred_cleanups(TrackedSpawnNative& native) noexcept
{
    if (native.cleanup_mask == 0u || !native.thread_ready || !native.thread_ready())
        return;
    while (native.cleanup_mask != 0u) {
        const unsigned bit = static_cast<unsigned>(std::countr_zero(native.cleanup_mask));
        native.cleanup_mask &= ~(uint64_t{1} << bit);
        if (bit >= native.slots.size())
            break;
        auto& slot = native.slots[bit];
        if (!slot.occupied || !slot.pending_cleanup)
            continue;
        TrackedSpawnRecoveryRecord rec =
            make_recovery_from_slot(slot, slot.handle_lo, slot.handle_hi, slot.unpin_faulted);
        slot = {};
        (void)dispatch_cancelled_entity_cleanup(native, rec);
    }
}

bool model_is_hot(const TrackedSpawnNative& native, uint64_t model) noexcept
{
    for (const uint64_t cached : native.hot_models) {
        if (cached == model)
            return true;
    }
    return false;
}

void remember_model(TrackedSpawnNative& native, uint64_t model) noexcept
{
    native.hot_models[native.hot_cursor % native.hot_models.size()] = model;
    native.hot_cursor = static_cast<uint8_t>((native.hot_cursor + 1u) % native.hot_models.size());
}

void forget_model(TrackedSpawnNative& native, uint64_t model) noexcept
{
    for (uint64_t& cached : native.hot_models) {
        if (cached == model)
            cached = 0u;
    }
}

bool request_model_if_needed(TrackedSpawnNative& native, uint64_t model) noexcept
{
    if (!native.request_model)
        return true;
    alignas(32) uint64_t arg_cells[4]{model, 0u, 0u, 0u};
    alignas(32) uint64_t result_cells[16]{};
    if (native.has_model_loaded) {
        HandlerCall loaded_call{
            reinterpret_cast<GameNativeHandler>(native.has_model_loaded),
            TrackedSpawnCall{arg_cells, result_cells, 1, 0},
        };
        const FaultReport report = invoke_guarded(call_handler_thunk, &loaded_call);
        if (report.faulted) {
            if (native.on_fault)
                native.on_fault("has_model_loaded", native.has_model_loaded, report);
            native.disabled.store(true, std::memory_order_release);
            return false;
        }
        if ((result_cells[0] & 0xFFu) != 0u) {
            forget_model(native, model);
            return true;
        }
        result_cells[0] = 0u;
    }
    if (model_is_hot(native, model))
        return true;
    HandlerCall call{
        reinterpret_cast<GameNativeHandler>(native.request_model),
        TrackedSpawnCall{arg_cells, result_cells, 1, 0},
    };
    const FaultReport report = invoke_guarded(call_handler_thunk, &call);
    if (report.faulted) {
        if (native.on_fault)
            native.on_fault("request_model", native.request_model, report);
        native.disabled.store(true, std::memory_order_release);
        return false;
    }
    remember_model(native, model);
    return true;
}

void collect_tracked_spawns_with_owner(TrackedSpawnNative& native, uintptr_t owner) noexcept
{
    drain_deferred_cleanups(native);
    if (owner == 0u || native.live_mask == 0u || !native.probe_task)
        return;

    uint64_t mask = native.live_mask;
    while (mask != 0u) {
        const unsigned bit = static_cast<unsigned>(std::countr_zero(mask));
        mask &= mask - 1u;
        if (bit >= native.slots.size())
            break;
        auto& slot = native.slots[bit];
        if (!slot.occupied || slot.collector != owner)
            continue;

        TrackedSpawnTaskProbe probe{};
        if (!native.probe_task(owner, slot.holder_words[0], probe) || !probe.finished)
            continue;

        bool unpin_faulted = false;
        if (slot.pinned && native.unpin_task) {
            PinCall call{native.unpin_task, slot.holder_words.data(), nullptr};
            const FaultReport report = invoke_guarded(pin_thunk, &call);
            if (report.faulted) {
                unpin_faulted = true;
                native.disabled.store(true, std::memory_order_release);
                if (native.on_fault) {
                    native.on_fault("unpin_task",
                                    reinterpret_cast<const void*>(native.unpin_task), report);
                }
            }
        }

        native.live_mask &= ~(uint64_t{1} << bit);
        native.pending.fetch_sub(1u, std::memory_order_release);
        slot.pinned = false;
        slot.collector = 0u;
        slot.holder_words = {};

        const bool has_valid_handle =
            probe.succeeded && (probe.handle_lo != 0u || probe.handle_hi != 0u);

        if (slot.cancel_on_complete) {
            TrackedSpawnRecoveryRecord rec =
                make_recovery_from_slot(slot, has_valid_handle ? probe.handle_lo : 0u,
                                        has_valid_handle ? probe.handle_hi : 0u, unpin_faulted);
            slot = {};
            if (has_valid_handle) {
                (void)dispatch_cancelled_entity_cleanup(native, rec);
            } else {
                rec.disposition = TrackedSpawnDisposition::failed;
                record_recovery(native, rec);
            }
        } else if (slot.detached) {
            // Released via _CREATE_RELEASE: unpin and reclaim without deleting entity.
            slot = {};
        } else if (has_valid_handle) {
            // Preserve a successful entity handle even if task unpin faulted (#503).
            slot.state = TrackedSpawnState::ready;
            slot.handle_lo = probe.handle_lo;
            slot.handle_hi = probe.handle_hi;
            slot.unpin_faulted = unpin_faulted;
            if (unpin_faulted) {
                TrackedSpawnRecoveryRecord rec =
                    make_recovery_from_slot(slot, probe.handle_lo, probe.handle_hi, true);
                rec.disposition = TrackedSpawnDisposition::ready;
                record_recovery(native, rec);
            }
        } else {
            slot.state = TrackedSpawnState::failed;
            slot.handle_lo = 0u;
            slot.handle_hi = 0u;
            slot.unpin_faulted = unpin_faulted;
        }

        if (unpin_faulted)
            return;
    }
}

bool id_in_use(const TrackedSpawnNative& native, uint32_t id) noexcept
{
    if (id == 0u)
        return true;
    for (const auto& slot : native.slots) {
        if (!slot.occupied)
            continue;
        if (!slot.detached && slot.id == id)
            return true;
        if (slot.cancel_on_complete && slot.origin_id == id)
            return true;
    }
    return false;
}

uint32_t allocate_request_id(TrackedSpawnNative& native) noexcept
{
    uint32_t candidate = native.next_id;
    for (std::size_t tries = 0u; tries <= tracked_spawn_capacity + 1u; ++tries) {
        ++candidate;
        if (candidate == 0u)
            candidate = 1u;
        if (!id_in_use(native, candidate)) {
            native.next_id = candidate;
            if (auto* const stale = find_recovery_record_mut(native, candidate)) {
                if (stale->disposition != TrackedSpawnDisposition::unresolved)
                    *stale = {};
            }
            return candidate;
        }
    }
    return 0u;
}

std::size_t find_free_slot(const TrackedSpawnNative& native) noexcept
{
    for (std::size_t i = 0u; i < native.slots.size(); ++i) {
        if (!native.slots[i].occupied)
            return i;
    }
    return tracked_spawn_capacity;
}

TrackedSpawnNative::Slot* find_active_slot(TrackedSpawnNative& native, uint32_t id) noexcept
{
    if (id == 0u)
        return nullptr;
    for (auto& slot : native.slots) {
        if (slot.occupied && !slot.detached && slot.id == id)
            return &slot;
    }
    return nullptr;
}

const TrackedSpawnNative::Slot* find_active_slot(const TrackedSpawnNative& native,
                                                 uint32_t id) noexcept
{
    if (id == 0u)
        return nullptr;
    for (const auto& slot : native.slots) {
        if (slot.occupied && !slot.detached && slot.id == id)
            return &slot;
    }
    return nullptr;
}

TrackedSpawnNative::Slot* find_cancelled_slot(TrackedSpawnNative& native, uint32_t id) noexcept
{
    if (id == 0u)
        return nullptr;
    for (auto& slot : native.slots) {
        if (slot.occupied && slot.cancel_on_complete && slot.origin_id == id)
            return &slot;
    }
    return nullptr;
}

const TrackedSpawnNative::Slot* find_cancelled_slot(const TrackedSpawnNative& native,
                                                    uint32_t id) noexcept
{
    if (id == 0u)
        return nullptr;
    for (const auto& slot : native.slots) {
        if (slot.occupied && slot.cancel_on_complete && slot.origin_id == id)
            return &slot;
    }
    return nullptr;
}

TrackedSpawnDisposition cancel_slot_at(TrackedSpawnNative& native, std::size_t index,
                                       bool is_timeout) noexcept
{
    auto& slot = native.slots[index];
    if (!slot.occupied)
        return TrackedSpawnDisposition::unknown;

    if ((native.live_mask & (uint64_t{1} << static_cast<unsigned>(index))) != 0u) {
        slot.cancel_on_complete = true;
        slot.detached = true;
        if (is_timeout)
            slot.timed_out = true;
        slot.id = 0u;
        return TrackedSpawnDisposition::cancel_pending;
    }

    if (slot.state == TrackedSpawnState::ready &&
        (slot.handle_lo != 0u || slot.handle_hi != 0u)) {
        if (is_timeout)
            slot.timed_out = true;
        if (native.thread_ready && native.thread_ready()) {
            TrackedSpawnRecoveryRecord rec =
                make_recovery_from_slot(slot, slot.handle_lo, slot.handle_hi, slot.unpin_faulted);
            slot = {};
            return dispatch_cancelled_entity_cleanup(native, rec);
        }
        // Off-script-thread cancel of a ready slot: defer entity deletion until
        // the next script-thread collect_tracked_spawns tick.
        slot.cancel_on_complete = true;
        slot.detached = true;
        slot.pending_cleanup = true;
        slot.id = 0u;
        native.cleanup_mask |= (uint64_t{1} << static_cast<unsigned>(index));
        return TrackedSpawnDisposition::cancel_pending;
    }

    TrackedSpawnRecoveryRecord rec = make_recovery_from_slot(slot, 0u, 0u, slot.unpin_faulted);
    if (is_timeout)
        rec.timed_out = true;
    rec.disposition = TrackedSpawnDisposition::failed;
    slot = {};
    record_recovery(native, rec);
    return TrackedSpawnDisposition::failed;
}

TrackedSpawnDisposition cancel_or_timeout_by_id(TrackedSpawnNative& native, uint32_t id,
                                                bool is_timeout) noexcept
{
    if (id == 0u)
        return TrackedSpawnDisposition::unknown;
    if (native.thread_ready && native.thread_ready())
        collect_tracked_spawns(native);

    if (TrackedSpawnNative::Slot* const slot = find_active_slot(native, id)) {
        const std::size_t index = static_cast<std::size_t>(slot - native.slots.data());
        return cancel_slot_at(native, index, is_timeout);
    }
    if (TrackedSpawnNative::Slot* const pending_cancel = find_cancelled_slot(native, id)) {
        if (is_timeout)
            pending_cancel->timed_out = true;
        return TrackedSpawnDisposition::cancel_pending;
    }
    if (const TrackedSpawnRecoveryRecord* const rec = find_recovery_record(native, id))
        return rec->disposition;
    return TrackedSpawnDisposition::unknown;
}

bool pin_slot_task(TrackedSpawnNative& native, std::size_t slot_index, uintptr_t owner,
                   uint64_t task) noexcept
{
    auto& slot = native.slots[slot_index];
    if (!native.pin_task || !native.unpin_task || !native.probe_task || owner == 0u) {
        // Offline/test host without GC task pinning: leave pending for synthetic tests
        // or treat task pointer directly if caller injected a probe without pin_task.
        if (native.probe_task && owner != 0u) {
            slot.holder_words[0] = static_cast<uint32_t>(task);
            slot.collector = owner;
            slot.pinned = false;
            native.live_mask |= (uint64_t{1} << static_cast<unsigned>(slot_index));
            native.pending.fetch_add(1u, std::memory_order_release);
            return true;
        }
        return false;
    }
    if (task < 0x10000u)
        return false;
    PinCall call{native.pin_task, slot.holder_words.data(),
                 reinterpret_cast<void*>(static_cast<uintptr_t>(task))};
    const FaultReport report = invoke_guarded(pin_thunk, &call);
    if (report.faulted) {
        if (native.on_fault)
            native.on_fault("pin_task", reinterpret_cast<const void*>(native.pin_task), report);
        native.disabled.store(true, std::memory_order_release);
        return false;
    }
    if (slot.holder_words[0] == 0u)
        return false;
    slot.collector = owner;
    slot.pinned = true;
    native.live_mask |= (uint64_t{1} << static_cast<unsigned>(slot_index));
    native.pending.fetch_add(1u, std::memory_order_release);
    return true;
}

bool prepare_tracked_submit(TrackedSpawnNative& native, std::size_t& out_slot_index,
                            uintptr_t& out_owner) noexcept
{
    drain_deferred_cleanups(native);
    if (native.stopping.load(std::memory_order_acquire) ||
        native.disabled.load(std::memory_order_acquire)) {
        if (native.live_mask != 0u && native.collector && native.probe_task)
            collect_tracked_spawns_with_owner(native, native.collector());
        return false;
    }
    out_owner = native.collector ? native.collector() : 0u;
    if (out_owner != 0u && native.live_mask != 0u && native.probe_task) {
        collect_tracked_spawns_with_owner(native, out_owner);
        if (native.stopping.load(std::memory_order_acquire) ||
            native.disabled.load(std::memory_order_acquire))
            return false;
    }
    if (!native.natives)
        return false;
    if (out_owner == 0u || !native.probe_task)
        return false;
    if (native.unpin_task && !native.pin_task)
        return false;
    out_slot_index = find_free_slot(native);
    return out_slot_index < tracked_spawn_capacity;
}

uint32_t finish_tracked_submit(TrackedSpawnNative& native, std::size_t slot_index,
                               uintptr_t owner, uint64_t task, TrackedSpawnKind kind,
                               uint64_t model_hash) noexcept
{
    if (task == 0u) {
        native.last_submit_outcome = TrackedSpawnSubmitOutcome::refused_before_dispatch;
        return 0u;
    }
    const uint64_t owner_id = effective_owner_id(native);
    const uint64_t epoch = effective_world_epoch(native);
    auto& slot = native.slots[slot_index];
    slot = {};
    if (!pin_slot_task(native, slot_index, owner, task)) {
        slot = {};
        TrackedSpawnRecoveryRecord rec{};
        rec.request_id = 0u;
        rec.kind = kind;
        rec.disposition = TrackedSpawnDisposition::unresolved;
        rec.owner_id = owner_id;
        rec.model_hash = model_hash;
        rec.world_epoch = epoch;
        rec.pin_lost_after_dispatch = true;
        record_recovery(native, rec);
        ++native.uncertain_dispatch_count;
        native.last_submit_outcome = TrackedSpawnSubmitOutcome::uncertain_after_dispatch;
        return 0u;
    }
    const uint32_t id = allocate_request_id(native);
    if (id == 0u) {
        // Should be unreachable while a free slot existed, but keep pin alive and arm cleanup.
        slot.occupied = true;
        slot.detached = true;
        slot.cancel_on_complete = true;
        slot.kind = kind;
        slot.owner_id = owner_id;
        slot.model_hash = model_hash;
        slot.world_epoch = epoch;
        slot.state = TrackedSpawnState::pending;
        native.last_submit_outcome = TrackedSpawnSubmitOutcome::uncertain_after_dispatch;
        return 0u;
    }
    slot.id = id;
    slot.origin_id = id;
    slot.kind = kind;
    slot.owner_id = owner_id;
    slot.model_hash = model_hash;
    slot.world_epoch = epoch;
    slot.occupied = true;
    slot.detached = false;
    slot.cancel_on_complete = false;
    slot.timed_out = false;
    slot.pending_cleanup = false;
    slot.unpin_faulted = false;
    slot.state = TrackedSpawnState::pending;
    native.last_submit_outcome = TrackedSpawnSubmitOutcome::submitted;
    return id;
}

} // namespace

void collect_tracked_spawns(TrackedSpawnNative& native) noexcept
{
    if (!native.thread_ready || !native.thread_ready())
        return;
    drain_deferred_cleanups(native);
    if (native.live_mask == 0u || !native.collector || !native.probe_task)
        return;
    collect_tracked_spawns_with_owner(native, native.collector());
}

void release_all_tracked_spawns(TrackedSpawnNative& native) noexcept
{
    collect_tracked_spawns(native);
    for (std::size_t i = 0u; i < native.slots.size(); ++i) {
        auto& slot = native.slots[i];
        if (!slot.occupied)
            continue;
        if (slot.cancel_on_complete)
            continue; // preserve armed late-arrival cleanup on already-cancelled requests
        if ((native.live_mask & (uint64_t{1} << static_cast<unsigned>(i))) != 0u) {
            slot.detached = true;
            slot.id = 0u;
        } else {
            slot = {};
        }
    }
}

TrackedSpawnDisposition cancel_tracked_spawn(TrackedSpawnNative& native, uint32_t id) noexcept
{
    return cancel_or_timeout_by_id(native, id, false);
}

TrackedSpawnDisposition timeout_tracked_spawn(TrackedSpawnNative& native, uint32_t id) noexcept
{
    return cancel_or_timeout_by_id(native, id, true);
}

std::size_t cancel_owner_tracked_spawns(TrackedSpawnNative& native, uint64_t owner_id) noexcept
{
    if (owner_id == 0u)
        return 0u;
    if (native.thread_ready && native.thread_ready())
        collect_tracked_spawns(native);

    std::size_t cancelled = 0u;
    for (std::size_t i = 0u; i < native.slots.size(); ++i) {
        const auto& slot = native.slots[i];
        if (!slot.occupied || slot.detached || slot.cancel_on_complete || slot.owner_id != owner_id)
            continue;
        const TrackedSpawnDisposition disp = cancel_slot_at(native, i, false);
        if (disp != TrackedSpawnDisposition::unknown)
            ++cancelled;
    }
    return cancelled;
}

bool adopt_tracked_spawn(TrackedSpawnNative& native, uint32_t id, uint64_t new_owner_id,
                         uint64_t expected_owner_id) noexcept
{
    if (id == 0u || new_owner_id == 0u)
        return false;
    TrackedSpawnNative::Slot* const slot = find_active_slot(native, id);
    if (!slot || slot->cancel_on_complete)
        return false;
    if (expected_owner_id != 0u && slot->owner_id != expected_owner_id)
        return false;
    slot->owner_id = new_owner_id;
    return true;
}

TrackedSpawnDisposition query_tracked_spawn_disposition(
    const TrackedSpawnNative& native, uint32_t id,
    TrackedSpawnRecoveryRecord* out_record) noexcept
{
    if (out_record)
        *out_record = {};
    if (id == 0u)
        return TrackedSpawnDisposition::unknown;

    if (const TrackedSpawnNative::Slot* const active = find_active_slot(native, id)) {
        const TrackedSpawnDisposition disp =
            active->state == TrackedSpawnState::ready    ? TrackedSpawnDisposition::ready
            : active->state == TrackedSpawnState::failed ? TrackedSpawnDisposition::failed
                                                         : TrackedSpawnDisposition::pending;
        if (out_record) {
            *out_record = make_recovery_from_slot(*active, active->handle_lo, active->handle_hi,
                                                  active->unpin_faulted);
            out_record->disposition = disp;
        }
        return disp;
    }
    if (const TrackedSpawnNative::Slot* const cancelled = find_cancelled_slot(native, id)) {
        if (out_record) {
            *out_record = make_recovery_from_slot(*cancelled, cancelled->handle_lo,
                                                  cancelled->handle_hi, cancelled->unpin_faulted);
            out_record->disposition = TrackedSpawnDisposition::cancel_pending;
        }
        return TrackedSpawnDisposition::cancel_pending;
    }
    if (const TrackedSpawnRecoveryRecord* const rec = find_recovery_record(native, id)) {
        if (out_record)
            *out_record = *rec;
        return rec->disposition;
    }
    return TrackedSpawnDisposition::unknown;
}

uint64_t notify_tracked_spawn_world_change(TrackedSpawnNative& native) noexcept
{
    ++native.world_epoch;
    return effective_world_epoch(native);
}

std::size_t find_unresolved_tracked_spawns(const TrackedSpawnNative& native,
                                           TrackedSpawnRecoveryRecord* out,
                                           std::size_t capacity) noexcept
{
    std::size_t count = 0u;
    for (const auto& rec : native.recovery_log) {
        if (!rec.active || rec.disposition != TrackedSpawnDisposition::unresolved)
            continue;
        if (out && count < capacity)
            out[count] = rec;
        ++count;
    }
    return count;
}

bool acknowledge_tracked_spawn_recovery(TrackedSpawnNative& native, uint32_t request_id) noexcept
{
    if (request_id == 0u) {
        bool cleared = false;
        for (auto& rec : native.recovery_log) {
            if (rec.active && rec.request_id == 0u &&
                rec.disposition == TrackedSpawnDisposition::unresolved) {
                rec = {};
                cleared = true;
            }
        }
        return cleared;
    }
    if (TrackedSpawnRecoveryRecord* const rec = find_recovery_record_mut(native, request_id)) {
        *rec = {};
        return true;
    }
    return false;
}

vise_status_t tracked_ped_spawn_native(void* user, NativeCallContext& ctx) noexcept
{
    auto* const native_ptr = static_cast<TrackedSpawnNative*>(user);
    if (!native_ptr)
        return VISE_ERR_INTERNAL;
    auto& native = *native_ptr;
    if (native.disabled.load(std::memory_order_acquire))
        return VISE_ERR_UNAVAILABLE;
    if (!native.thread_ready || !native.thread_ready())
        return VISE_ERR_UNAVAILABLE;
    if (!native.natives || !native.find_ped_task_token)
        return VISE_ERR_INTERNAL;
    if (ctx.arg_count < tracked_ped_spawn_native_args)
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
    if (std::fabs(x) >= kSpawnCoordLimitXY || std::fabs(y) >= kSpawnCoordLimitXY) {
        native.last_submit_outcome = TrackedSpawnSubmitOutcome::refused_before_dispatch;
        ctx.set_return_u64(0u);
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
            native.last_submit_outcome = TrackedSpawnSubmitOutcome::refused_before_dispatch;
            ctx.set_return_u64(0u);
            return VISE_OK;
        }
        if (decision.action == SpawnAction::replace && decision.model_hash != 0u)
            model = decision.model_hash;
    }

    std::size_t slot_index = tracked_spawn_capacity;
    uintptr_t owner = 0u;
    if (!prepare_tracked_submit(native, slot_index, owner)) {
        native.last_submit_outcome = TrackedSpawnSubmitOutcome::refused_before_dispatch;
        if (native.stopping.load(std::memory_order_acquire) ||
            native.disabled.load(std::memory_order_acquire))
            return VISE_ERR_UNAVAILABLE;
        ctx.set_return_u64(0u);
        return VISE_OK;
    }

    const uint32_t token = native.find_ped_task_token();
    if (token == 0u) {
        native.last_submit_outcome = TrackedSpawnSubmitOutcome::refused_before_dispatch;
        ctx.set_return_u64(0u);
        return VISE_OK;
    }

    SpawnInterceptor::ScopedBypass game_hook_bypass;
    if (!request_model_if_needed(native, model)) {
        native.last_submit_outcome = TrackedSpawnSubmitOutcome::refused_before_dispatch;
        return VISE_ERR_INTERNAL;
    }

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
    if (native.natives->invoke(kCreatePedOutfitVariantHash, inner) != VISE_OK) {
        native.last_submit_outcome = TrackedSpawnSubmitOutcome::refused_before_dispatch;
        ctx.set_return_u64(0u);
        return VISE_OK;
    }
    const uint64_t task = inner.return_count != 0u ? inner.returns[0] : 0u;
    const uint32_t id =
        finish_tracked_submit(native, slot_index, owner, task, TrackedSpawnKind::ped, model);
    if (native.disabled.load(std::memory_order_acquire))
        return VISE_ERR_INTERNAL;
    ctx.set_return_u64(static_cast<uint64_t>(id));
    return VISE_OK;
}

vise_status_t tracked_vehicle_spawn_native(void* user, NativeCallContext& ctx) noexcept
{
    auto* const native_ptr = static_cast<TrackedSpawnNative*>(user);
    if (!native_ptr)
        return VISE_ERR_INTERNAL;
    auto& native = *native_ptr;
    if (native.disabled.load(std::memory_order_acquire))
        return VISE_ERR_UNAVAILABLE;
    if (!native.thread_ready || !native.thread_ready())
        return VISE_ERR_UNAVAILABLE;
    if (!native.natives || !native.find_vehicle_task_token)
        return VISE_ERR_INTERNAL;
    if (ctx.arg_count < tracked_vehicle_spawn_native_args)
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
    if (std::fabs(x) >= kSpawnCoordLimitXY || std::fabs(y) >= kSpawnCoordLimitXY) {
        native.last_submit_outcome = TrackedSpawnSubmitOutcome::refused_before_dispatch;
        ctx.set_return_u64(0u);
        return VISE_OK;
    }

    if (native.interceptor) {
        SpawnRequest req{};
        req.kind = SpawnKind::vehicle;
        req.source = SpawnSource::vise_native;
        req.model_hash = model;
        req.x = x;
        req.y = y;
        req.z = z;
        req.heading = heading;
        const SpawnDecision decision = native.interceptor->evaluate(req);
        if (decision.action == SpawnAction::block) {
            native.last_submit_outcome = TrackedSpawnSubmitOutcome::refused_before_dispatch;
            ctx.set_return_u64(0u);
            return VISE_OK;
        }
        if (decision.action == SpawnAction::replace && decision.model_hash != 0u)
            model = decision.model_hash;
    }

    std::size_t slot_index = tracked_spawn_capacity;
    uintptr_t owner = 0u;
    if (!prepare_tracked_submit(native, slot_index, owner)) {
        native.last_submit_outcome = TrackedSpawnSubmitOutcome::refused_before_dispatch;
        if (native.stopping.load(std::memory_order_acquire) ||
            native.disabled.load(std::memory_order_acquire))
            return VISE_ERR_UNAVAILABLE;
        ctx.set_return_u64(0u);
        return VISE_OK;
    }

    const uint32_t token = native.find_vehicle_task_token();
    if (token == 0u) {
        native.last_submit_outcome = TrackedSpawnSubmitOutcome::refused_before_dispatch;
        ctx.set_return_u64(0u);
        return VISE_OK;
    }

    SpawnInterceptor::ScopedBypass game_hook_bypass;
    if (!request_model_if_needed(native, model)) {
        native.last_submit_outcome = TrackedSpawnSubmitOutcome::refused_before_dispatch;
        return VISE_ERR_INTERNAL;
    }

    // VEHICLE::_CREATE_VEHICLE_FROM_SETUP_ASYNC (0xE964952958DEF7B3, 14 cells):
    // Verified 1.0.2.1 layout matching scarlett::make_vehicle_create_task_call.
    NativeCallContext inner{};
    inner.push_u64(model);
    inner.push_u64(0u);
    inner.push_u64(0u);
    inner.push_u64(0xFFFFFFFF00000000ull); // region -1
    inner.push_u64(pos_lo);
    inner.push_u64(pos_hi);
    inner.push_f32(heading);
    inner.push_u64(0x10100u);
    inner.push_u64(0u);
    inner.push_u64(0u);
    inner.push_u64(0xBF80000000000000ull);
    inner.push_u64(0u);
    inner.push_u64(0u);
    inner.push_u64(static_cast<uint64_t>(token));
    if (native.natives->invoke(kCreateVehicleFromSetupAsyncHash, inner) != VISE_OK) {
        native.last_submit_outcome = TrackedSpawnSubmitOutcome::refused_before_dispatch;
        ctx.set_return_u64(0u);
        return VISE_OK;
    }
    const uint64_t task = inner.return_count != 0u ? inner.returns[0] : 0u;
    const uint32_t id =
        finish_tracked_submit(native, slot_index, owner, task, TrackedSpawnKind::vehicle, model);
    if (native.disabled.load(std::memory_order_acquire))
        return VISE_ERR_INTERNAL;
    ctx.set_return_u64(static_cast<uint64_t>(id));
    return VISE_OK;
}

vise_status_t tracked_object_spawn_native(void* user, NativeCallContext& ctx) noexcept
{
    auto* const native_ptr = static_cast<TrackedSpawnNative*>(user);
    if (!native_ptr)
        return VISE_ERR_INTERNAL;
    auto& native = *native_ptr;
    if (native.disabled.load(std::memory_order_acquire))
        return VISE_ERR_UNAVAILABLE;
    if (!native.thread_ready || !native.thread_ready())
        return VISE_ERR_UNAVAILABLE;
    if (!native.natives || !native.find_object_task_token)
        return VISE_ERR_INTERNAL;
    if (ctx.arg_count < tracked_object_spawn_native_min_args)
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
    if (std::fabs(x) >= kSpawnCoordLimitXY || std::fabs(y) >= kSpawnCoordLimitXY ||
        std::fabs(z) >= kSpawnCoordLimitZ) {
        native.last_submit_outcome = TrackedSpawnSubmitOutcome::refused_before_dispatch;
        ctx.set_return_u64(0u);
        return VISE_OK;
    }

    std::size_t slot_index = tracked_spawn_capacity;
    uintptr_t owner = 0u;
    if (!prepare_tracked_submit(native, slot_index, owner)) {
        native.last_submit_outcome = TrackedSpawnSubmitOutcome::refused_before_dispatch;
        if (native.stopping.load(std::memory_order_acquire) ||
            native.disabled.load(std::memory_order_acquire))
            return VISE_ERR_UNAVAILABLE;
        ctx.set_return_u64(0u);
        return VISE_OK;
    }

    const uint32_t token = native.find_object_task_token();
    if (token == 0u) {
        native.last_submit_outcome = TrackedSpawnSubmitOutcome::refused_before_dispatch;
        ctx.set_return_u64(0u);
        return VISE_OK;
    }

    if (!request_model_if_needed(native, model)) {
        native.last_submit_outcome = TrackedSpawnSubmitOutcome::refused_before_dispatch;
        return VISE_ERR_INTERNAL;
    }

    NativeCallContext inner{};
    inner.push_u64(model);
    inner.push_u64(pos_lo);
    inner.push_u64(pos_hi);
    inner.push_u64(0u);                // bRegisterAsNetworkObject = false
    inner.push_u64(1u);                // bScriptHostObject = true
    inner.push_u64(0u);                // mandatory unread padding
    inner.push_u64(dynamic ? 1u : 0u); // bDynamic
    inner.push_u64(0u);                // bForceToBeObject = false
    inner.push_u64(0u);                // flags = 0
    inner.push_u64(0u);                // owner/callback = 0
    inner.push_u64(static_cast<uint64_t>(token));
    if (native.natives->invoke(kCreateObjectNoOffsetHash, inner) != VISE_OK) {
        native.last_submit_outcome = TrackedSpawnSubmitOutcome::refused_before_dispatch;
        ctx.set_return_u64(0u);
        return VISE_OK;
    }
    const uint64_t task = inner.return_count != 0u ? inner.returns[0] : 0u;
    const uint32_t id =
        finish_tracked_submit(native, slot_index, owner, task, TrackedSpawnKind::object, model);
    if (native.disabled.load(std::memory_order_acquire))
        return VISE_ERR_INTERNAL;
    ctx.set_return_u64(static_cast<uint64_t>(id));
    return VISE_OK;
}

vise_status_t tracked_spawn_result_native(void* user, NativeCallContext& ctx) noexcept
{
    auto* const native_ptr = static_cast<TrackedSpawnNative*>(user);
    if (!native_ptr)
        return VISE_ERR_INTERNAL;
    auto& native = *native_ptr;
    if (!native.thread_ready || !native.thread_ready())
        return VISE_ERR_UNAVAILABLE;
    if (ctx.arg_count < 1u)
        return VISE_ERR_INVALID_ARG;

    collect_tracked_spawns(native);
    const uint32_t id = static_cast<uint32_t>(ctx.arg_u64(0));
    const TrackedSpawnNative::Slot* const slot = find_active_slot(native, id);
    if (!slot) {
        ctx.set_return_i32(static_cast<int32_t>(TrackedSpawnState::unknown), 0u);
        ctx.set_return_u64(0u, 1u);
        ctx.set_return_u64(0u, 2u);
        return VISE_OK;
    }

    ctx.set_return_i32(static_cast<int32_t>(slot->state), 0u);
    if (slot->state == TrackedSpawnState::ready) {
        ctx.set_return_u64(slot->handle_lo, 1u);
        ctx.set_return_u64(slot->handle_hi, 2u);
    } else {
        ctx.set_return_u64(0u, 1u);
        ctx.set_return_u64(0u, 2u);
    }
    return VISE_OK;
}

vise_status_t tracked_spawn_release_native(void* user, NativeCallContext& ctx) noexcept
{
    auto* const native_ptr = static_cast<TrackedSpawnNative*>(user);
    if (!native_ptr)
        return VISE_ERR_INTERNAL;
    auto& native = *native_ptr;
    if (!native.thread_ready || !native.thread_ready())
        return VISE_ERR_UNAVAILABLE;
    if (ctx.arg_count < 1u)
        return VISE_ERR_INVALID_ARG;

    collect_tracked_spawns(native);
    const uint32_t id = static_cast<uint32_t>(ctx.arg_u64(0));
    TrackedSpawnNative::Slot* const slot = find_active_slot(native, id);
    if (!slot) {
        ctx.set_return_i32(0);
        return VISE_OK;
    }
    const std::size_t index = static_cast<std::size_t>(slot - native.slots.data());
    if ((native.live_mask & (uint64_t{1} << static_cast<unsigned>(index))) != 0u) {
        // Still pinned in the game's GC table: drop the caller's request id now
        // and let collect_tracked_spawns unpin and reclaim the slot once finished.
        slot->detached = true;
        slot->id = 0u;
    } else {
        *slot = {};
    }
    ctx.set_return_i32(1);
    return VISE_OK;
}

vise_status_t tracked_spawn_cancel_native(void* user, NativeCallContext& ctx) noexcept
{
    auto* const native_ptr = static_cast<TrackedSpawnNative*>(user);
    if (!native_ptr)
        return VISE_ERR_INTERNAL;
    auto& native = *native_ptr;
    if (!native.thread_ready || !native.thread_ready())
        return VISE_ERR_UNAVAILABLE;
    if (ctx.arg_count < 1u)
        return VISE_ERR_INVALID_ARG;

    const uint32_t id = static_cast<uint32_t>(ctx.arg_u64(0));
    const TrackedSpawnDisposition disp = cancel_tracked_spawn(native, id);
    ctx.set_return_i32(static_cast<int32_t>(disp));
    return VISE_OK;
}

vise_status_t register_tracked_spawn_natives(NativeRegistry& registry,
                                             TrackedSpawnNative& native)
{
    struct Entry {
        uint64_t hash;
        NativeHandler fn;
        const char* name;
    };
    const Entry entries[] = {
        {tracked_ped_spawn_native_hash, &tracked_ped_spawn_native, tracked_ped_spawn_native_name},
        {tracked_vehicle_spawn_native_hash, &tracked_vehicle_spawn_native,
         tracked_vehicle_spawn_native_name},
        {tracked_object_spawn_native_hash, &tracked_object_spawn_native,
         tracked_object_spawn_native_name},
        {tracked_spawn_result_native_hash, &tracked_spawn_result_native,
         tracked_spawn_result_native_name},
        {tracked_spawn_release_native_hash, &tracked_spawn_release_native,
         tracked_spawn_release_native_name},
    };
    for (const auto& entry : entries) {
        if (registry.contains(entry.hash))
            return VISE_ERR_ALREADY_REGISTERED;
    }
    for (const auto& entry : entries) {
        const vise_status_t status =
            registry.register_native(entry.hash, entry.fn, &native, entry.name);
        if (status != VISE_OK)
            return status;
    }
    return VISE_OK;
}

} // namespace vise::core
