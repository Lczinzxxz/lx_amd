#include <vise/item_give.hpp>

#include <cstdint>

namespace vise::core {
namespace {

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

// Pins `task` into `holder`. False only on a fault. A give the game has
// already finished leaves no handle in the holder: nothing to collect then.
bool pin_task_guarded(ItemGiveNative& native, ItemGiveNative::Holder& holder,
                      uintptr_t owner, void* task) noexcept
{
    PinCall call{native.pin_task, holder.words.data(), task};
    const FaultReport report = invoke_guarded(pin_thunk, &call);
    if (report.faulted) {
        if (native.on_fault)
            native.on_fault("pin_task", reinterpret_cast<const void*>(native.pin_task), report);
        return false;
    }
    if (!holder.words[0]) {
        holder = {};
        return true;
    }
    holder.collector = owner;
    native.pending.fetch_add(1u, std::memory_order_release);
    return true;
}

void collect_item_tasks_with_owner(ItemGiveNative& native, uintptr_t owner) noexcept
{
    if (!owner || !native.finished || !native.unpin_task)
        return;
    for (auto& holder : native.holders) {
        if (holder.collector != owner || !native.finished(owner, holder.words[0]))
            continue;
        PinCall call{native.unpin_task, holder.words.data(), nullptr};
        const auto report = invoke_guarded(pin_thunk, &call);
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

} // namespace

void collect_item_tasks(ItemGiveNative& native) noexcept
{
    if (!native.pending.load(std::memory_order_acquire) || !native.thread_ready ||
        !native.thread_ready() || !native.collector || !native.finished || !native.unpin_task)
        return;
    collect_item_tasks_with_owner(native, native.collector());
}

vise_status_t item_give_native(void* user, NativeCallContext& ctx) noexcept
{
    auto* const native_ptr = static_cast<ItemGiveNative*>(user);
    if (!native_ptr)
        return VISE_ERR_INTERNAL;
    auto& native = *native_ptr;
    if (native.disabled.load(std::memory_order_acquire))
        return VISE_ERR_UNAVAILABLE;
    if (!native.thread_ready || !native.thread_ready())
        return VISE_ERR_UNAVAILABLE;
    if (!native.natives || !native.find_vehicle_task_token)
        return VISE_ERR_INTERNAL;
    if (ctx.arg_count < item_give_native_min_args || ctx.arg_count > item_give_native_max_args)
        return VISE_ERR_INVALID_ARG;

    const uint64_t ped_lo = ctx.arg_u64(0);
    const uint64_t ped_hi = ctx.arg_u64(1);
    const uint64_t item = ctx.arg_u64(2);
    const uint64_t count = ctx.arg_u64(3);
    const uint64_t fit = ctx.arg_count > item_give_native_min_args ? ctx.arg_u64(4)
                                                                   : item_give_default_fit;
    if ((ped_lo == 0u && ped_hi == 0u) || item == 0u || item > UINT32_MAX ||
        count < 1u || count > item_give_max_count || fit > 3u)
        return VISE_ERR_INVALID_ARG;
    // The task's fit cell, as the title's own menu fills it: keep (equip if
    // there is room), swap and drop, swap and remove, store.
    constexpr uint64_t kFitCells[4] = {0u, 1u | (1ull << 32u), 1u | (2ull << 32u), 2u};
    const uint64_t fit_cell = kFitCells[fit];

    const auto owner = native.collector ? native.collector() : 0u;
    if (owner != 0u && native.pending.load(std::memory_order_acquire) != 0u)
        collect_item_tasks_with_owner(native, owner);
    if (native.stopping.load(std::memory_order_acquire) ||
        native.disabled.load(std::memory_order_acquire))
        return VISE_ERR_UNAVAILABLE;
    if (!owner || !native.finished || !native.pin_task || !native.unpin_task)
        return VISE_ERR_UNAVAILABLE;

    // Reserve capacity before dispatch so no pinned handle is overwritten.
    ItemGiveNative::Holder* free_holder = nullptr;
    for (auto& holder : native.holders) {
        if (!holder.words[0]) {
            free_holder = &holder;
            break;
        }
    }
    if (!free_holder) {
        ctx.set_return_i32(0);
        return VISE_OK;
    }

    const uint32_t token = native.find_vehicle_task_token();
    if (token == 0u) {
        // Without the token the game cannot bind the task; refuse it instead
        // of submitting a call that corrupts the script heap.
        ctx.set_return_i32(0);
        return VISE_OK;
    }

    // WEAPON::_GIVE_WEAPON_TO_PED_WITH_OPTIONS (10 cells), as the title's own
    // give-item task: {ped.lo, ped.hi, 0, 0, item, count | 0xFFFFFFFF << 32,
    // 0xE4DF46D5 << 32, fit, 0, vehicle task token}.
    NativeCallContext inner{};
    inner.push_u64(ped_lo);
    inner.push_u64(ped_hi);
    inner.push_u64(0u);
    inner.push_u64(0u);
    inner.push_u64(item);
    inner.push_u64(count | (0xFFFFFFFFull << 32u));
    inner.push_u64(0xE4DF46D5ull << 32u);
    inner.push_u64(fit_cell);
    inner.push_u64(0u);
    inner.push_u64(static_cast<uint64_t>(token));
    const vise_status_t status = native.natives->invoke(item_give_game_native_hash, inner);
    if (status != VISE_OK) {
        ctx.set_return_i32(0);
        return VISE_OK;
    }
    const uint64_t task = inner.return_count != 0u ? inner.returns[0] : 0u;
    if (task >= 0x10000u &&
        !pin_task_guarded(native, *free_holder, owner,
                          reinterpret_cast<void*>(static_cast<uintptr_t>(task)))) {
        native.disabled.store(true, std::memory_order_release);
        return VISE_ERR_INTERNAL;
    }
    // A value below 0x10000 is no task object: report the give as not taken.
    ctx.set_return_i32(task >= 0x10000u ? 1 : 0);
    return VISE_OK;
}

} // namespace vise::core
