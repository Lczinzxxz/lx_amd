#include <vise/outfit_items.hpp>

#include <cstring>
#include <limits>
#include <utility>

namespace vise::core {
namespace {

struct LockCall {
    const OutfitItemsGame* game = nullptr;
};

struct ReadCall {
    const OutfitItemsGame* game = nullptr;
    uint32_t collection = 0u;
    uint32_t index = 0u;
    uint64_t item = 0u; // variant << 32 | item hash; 0 when there is none
};

void enter_thunk(void* user)
{
    const auto& call = *static_cast<LockCall*>(user);
    call.game->enter(call.game->lock);
}

void leave_thunk(void* user)
{
    const auto& call = *static_cast<LockCall*>(user);
    call.game->leave(call.game->lock);
}

// Runs with the game's lock held.
void read_thunk(void* user)
{
    auto& call = *static_cast<ReadCall*>(user);
    const auto* const record = static_cast<const unsigned char*>(call.game->record(call.collection));
    if (record == nullptr)
        return;
    uint32_t count = 0u;
    std::memcpy(&count, record + outfit_record_count_offset, sizeof(count));
    const unsigned char* items = nullptr;
    std::memcpy(&items, record + outfit_record_items_offset, sizeof(items));
    if (count > outfit_record_items_max || call.index >= count || items == nullptr)
        return;
    const unsigned char* const entry = items + static_cast<std::size_t>(call.index) * outfit_record_item_size;
    uint32_t hash = 0u;
    uint32_t variant = 0u;
    std::memcpy(&hash, entry, sizeof(hash));
    std::memcpy(&variant, entry + sizeof(hash), sizeof(variant));
    if (hash != 0u)
        call.item = (static_cast<uint64_t>(variant) << 32) | hash;
}

bool in_image(uint32_t rva, uint64_t image_base, uint32_t image_size) noexcept
{
    return rva != 0u && rva < image_size &&
           rva <= std::numeric_limits<uint64_t>::max() - image_base &&
           image_base + rva <= std::numeric_limits<uintptr_t>::max();
}

vise_status_t fault(OutfitItemsNative& native, const void* target, const FaultReport& report) noexcept
{
    native.disabled.store(true, std::memory_order_release);
    if (native.fault_latch)
        native.fault_latch->store(true, std::memory_order_release);
    if (native.on_fault)
        native.on_fault(target, report);
    return VISE_ERR_INTERNAL;
}

} // namespace

bool resolve_outfit_items(const OutfitItemsHook& hook, uint64_t image_base, uint32_t image_size,
                          OutfitItemsGame& out) noexcept
{
    if (image_base == 0u || !in_image(hook.lock, image_base, image_size) ||
        !in_image(hook.enter, image_base, image_size) ||
        !in_image(hook.leave, image_base, image_size) ||
        !in_image(hook.record, image_base, image_size))
        return false;
    OutfitItemsGame game{};
    game.lock = reinterpret_cast<void*>(static_cast<uintptr_t>(image_base + hook.lock));
    game.enter =
        reinterpret_cast<decltype(game.enter)>(static_cast<uintptr_t>(image_base + hook.enter));
    game.leave =
        reinterpret_cast<decltype(game.leave)>(static_cast<uintptr_t>(image_base + hook.leave));
    game.record = reinterpret_cast<decltype(game.record)>(
        static_cast<uintptr_t>(image_base + hook.record));
    out = game;
    return true;
}

vise_status_t outfit_collection_item_native(void* user, NativeCallContext& ctx) noexcept
{
    auto* const native = static_cast<OutfitItemsNative*>(user);
    if (!native || !native->thread_ready || !native->game.lock || !native->game.enter ||
        !native->game.leave || !native->game.record)
        return VISE_ERR_INTERNAL;
    if (native->disabled.load(std::memory_order_acquire) ||
        (native->fault_latch && native->fault_latch->load(std::memory_order_acquire)))
        return VISE_ERR_UNAVAILABLE;
    if (ctx.arg_count != outfit_collection_item_native_args)
        return VISE_ERR_INVALID_ARG;
    if (!native->thread_ready())
        return VISE_ERR_UNAVAILABLE;

    ReadCall call{};
    call.game = &native->game;
    call.collection = static_cast<uint32_t>(ctx.arg_u64(0));
    const auto index = static_cast<int32_t>(static_cast<uint32_t>(ctx.arg_u64(1)));
    // 0xFFFF in the low half is the game's "no collection".
    if (index >= 0 && (call.collection & 0xFFFFu) != 0xFFFFu) {
        call.index = static_cast<uint32_t>(index);
        LockCall lock{&native->game};
        const FaultReport entered = invoke_guarded(enter_thunk, &lock);
        if (entered.faulted)
            return fault(*native, reinterpret_cast<const void*>(native->game.enter), entered);
        // Leave the lock even when the read faults: a lock left held would
        // stall every other user of the game's outfit collections.
        const FaultReport read = invoke_guarded(read_thunk, &call);
        const FaultReport left = invoke_guarded(leave_thunk, &lock);
        if (read.faulted)
            return fault(*native, reinterpret_cast<const void*>(native->game.record), read);
        if (left.faulted)
            return fault(*native, reinterpret_cast<const void*>(native->game.leave), left);
    }

    ctx.set_return_u64(call.item, 0u);
    return VISE_OK;
}

bool outfit_items_from_located(const LocatorResult& located, OutfitItemsHook& out)
{
    if (!located.ok)
        return false;
    const auto lock = located.rva("lock");
    const auto enter = located.rva("enter");
    const auto leave = located.rva("leave");
    const auto record = located.rva("record");
    if (!lock.has_value() || !enter.has_value() || !leave.has_value() || !record.has_value())
        return false;
    OutfitItemsHook hook{};
    hook.lock = *lock;
    hook.enter = *enter;
    hook.leave = *leave;
    hook.record = *record;
    out = std::move(hook);
    return true;
}

} // namespace vise::core
