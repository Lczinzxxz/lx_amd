#include <vise/outfit_collections.hpp>

#include <limits>
#include <string_view>
#include <utility>

namespace vise::core {
namespace {

struct RequestCall {
    bool (VISE_GAME_CALL *fn)(uint32_t, uint8_t, const void*, const void*) = nullptr;
    uint32_t collection = 0u;
    bool taken = false;
};

void request_thunk(void* user)
{
    auto& call = *static_cast<RequestCall*>(user);
    // Empty delegates: the game copies 32 bytes from each.
    alignas(32) const unsigned char on_loaded[32]{};
    alignas(32) const unsigned char on_failed[32]{};
    call.taken = call.fn(call.collection, outfit_collection_load_owner, on_loaded, on_failed);
}

} // namespace

bool resolve_outfit_collections(const OutfitCollectionsHook& hook, uint64_t image_base,
                                uint32_t image_size, OutfitCollectionsGame& out) noexcept
{
    if (image_base == 0u || hook.request == 0u || hook.request >= image_size)
        return false;
    if (hook.request > std::numeric_limits<uint64_t>::max() - image_base)
        return false;
    const uint64_t address = image_base + hook.request;
    if (address > std::numeric_limits<uintptr_t>::max())
        return false;
    OutfitCollectionsGame game{};
    game.request = reinterpret_cast<decltype(game.request)>(static_cast<uintptr_t>(address));
    out = game;
    return true;
}

vise_status_t outfit_collection_load_native(void* user, NativeCallContext& ctx) noexcept
{
    auto* const native = static_cast<OutfitCollectionsNative*>(user);
    if (!native || !native->thread_ready || !native->game.request)
        return VISE_ERR_INTERNAL;
    if (native->disabled.load(std::memory_order_acquire) ||
        (native->fault_latch && native->fault_latch->load(std::memory_order_acquire)))
        return VISE_ERR_UNAVAILABLE;
    if (ctx.arg_count != outfit_collection_load_native_args)
        return VISE_ERR_INVALID_ARG;
    if (!native->thread_ready())
        return VISE_ERR_UNAVAILABLE;

    RequestCall call{native->game.request, static_cast<uint32_t>(ctx.arg_i32(0)), false};
    const FaultReport report = invoke_guarded(request_thunk, &call);
    if (report.faulted) {
        native->disabled.store(true, std::memory_order_release);
        if (native->fault_latch)
            native->fault_latch->store(true, std::memory_order_release);
        if (native->on_fault)
            native->on_fault(reinterpret_cast<const void*>(native->game.request), report);
        return VISE_ERR_INTERNAL;
    }
    ctx.set_return_u64(call.taken ? 1u : 0u);
    return VISE_OK;
}

bool outfit_collections_from_located(const LocatorResult& located, OutfitCollectionsHook& out)
{
    if (!located.ok)
        return false;
    const auto rva = located.rva("request");
    if (!rva.has_value())
        return false;
    OutfitCollectionsHook hook{};
    hook.request = *rva;
    out = std::move(hook);
    return true;
}

} // namespace vise::core
