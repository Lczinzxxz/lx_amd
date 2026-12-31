#include <vise/model_outfits.hpp>

#include <cstring>
#include <limits>
#include <utility>

namespace vise::core {
namespace {

struct RequestCall {
    const ModelOutfitsGame* game = nullptr;
    uint64_t model = 0u;
    uint32_t outfit = 0u;
    bool taken = false;
    unsigned char request[model_outfit_request_size]{};
};

// True when `outfit` is in the model's list of outfits: what the game's own
// MISC::_REQUEST_OUTFIT_FROM_MODEL checks before it asks for one.
bool model_has_outfit(const void* list, uint32_t outfit) noexcept
{
    const auto* const bytes = static_cast<const unsigned char*>(list);
    uint32_t count = 0u;
    std::memcpy(&count, bytes + model_outfit_list_count_offset, sizeof(count));
    const unsigned char* entries = nullptr;
    std::memcpy(&entries, bytes + model_outfit_list_entries_offset, sizeof(entries));
    if (count == 0u || count > model_outfit_list_max || entries == nullptr)
        return false;
    for (uint32_t i = 0u; i < count; ++i) {
        uint32_t hash = 0u;
        std::memcpy(&hash, entries + static_cast<std::size_t>(i) * model_outfit_entry_size,
                    sizeof(hash));
        if (hash == outfit)
            return true;
    }
    return false;
}

void request_thunk(void* user)
{
    auto& call = *static_cast<RequestCall*>(user);
    const ModelOutfitsGame& game = *call.game;
    const void* const list = game.outfits(call.model);
    if (list == nullptr || !model_has_outfit(list, call.outfit))
        return;

    alignas(16) unsigned char id[16]{};
    game.outfit_id(id, call.model, call.outfit);
    // None: no context and empty delegates (the game then registers no
    // callback; MISC::_REQUEST_OUTFIT_PRELOAD passes the same).
    alignas(32) const unsigned char context[32]{};
    alignas(32) const unsigned char on_loaded[32]{};
    alignas(32) const unsigned char on_failed[32]{};
    alignas(16) unsigned char out[16]{};
    game.request(out, id, model_outfit_request_owner, context, on_loaded, on_failed);

    // Taken: the game hands back the id itself. Refused: its empty request,
    // whose outfit hash is 0, as is that of an id the game could not make.
    uint32_t requested = 0u;
    std::memcpy(&requested, out, sizeof(requested));
    if (requested != call.outfit || std::memcmp(out, id, model_outfit_request_size) != 0)
        return;
    std::memcpy(call.request, out, model_outfit_request_size);
    call.taken = true;
}

bool in_image(uint32_t rva, uint64_t image_base, uint32_t image_size) noexcept
{
    return rva != 0u && rva < image_size &&
           rva <= std::numeric_limits<uint64_t>::max() - image_base &&
           image_base + rva <= std::numeric_limits<uintptr_t>::max();
}

} // namespace

bool resolve_model_outfits(const ModelOutfitsHook& hook, uint64_t image_base, uint32_t image_size,
                           ModelOutfitsGame& out) noexcept
{
    if (image_base == 0u || !in_image(hook.outfits, image_base, image_size) ||
        !in_image(hook.outfit_id, image_base, image_size) ||
        !in_image(hook.request, image_base, image_size))
        return false;
    ModelOutfitsGame game{};
    game.outfits = reinterpret_cast<decltype(game.outfits)>(
        static_cast<uintptr_t>(image_base + hook.outfits));
    game.outfit_id = reinterpret_cast<decltype(game.outfit_id)>(
        static_cast<uintptr_t>(image_base + hook.outfit_id));
    game.request = reinterpret_cast<decltype(game.request)>(
        static_cast<uintptr_t>(image_base + hook.request));
    out = game;
    return true;
}

vise_status_t model_outfit_request_native(void* user, NativeCallContext& ctx) noexcept
{
    auto* const native = static_cast<ModelOutfitsNative*>(user);
    if (!native || !native->thread_ready || !native->game.outfits || !native->game.outfit_id ||
        !native->game.request)
        return VISE_ERR_INTERNAL;
    if (native->disabled.load(std::memory_order_acquire) ||
        (native->fault_latch && native->fault_latch->load(std::memory_order_acquire)))
        return VISE_ERR_UNAVAILABLE;
    if (ctx.arg_count != model_outfit_request_native_args)
        return VISE_ERR_INVALID_ARG;
    if (!native->thread_ready())
        return VISE_ERR_UNAVAILABLE;

    RequestCall call{};
    call.game = &native->game;
    call.model = ctx.arg_u64(0);
    call.outfit = static_cast<uint32_t>(ctx.arg_u64(1));
    if (call.model != 0u && call.outfit != 0u) {
        const FaultReport report = invoke_guarded(request_thunk, &call);
        if (report.faulted) {
            native->disabled.store(true, std::memory_order_release);
            if (native->fault_latch)
                native->fault_latch->store(true, std::memory_order_release);
            if (native->on_fault)
                native->on_fault(reinterpret_cast<const void*>(native->game.request), report);
            return VISE_ERR_INTERNAL;
        }
    }

    // The request as an "h" value: bytes 0..7 and 8..11 of it, the rest zero.
    uint64_t lo = 0u;
    uint32_t hi = 0u;
    if (call.taken) {
        std::memcpy(&lo, call.request, sizeof(lo));
        std::memcpy(&hi, call.request + sizeof(lo), sizeof(hi));
    }
    ctx.set_return_u64(lo, 0u);
    ctx.set_return_u64(hi, 1u);
    return VISE_OK;
}

bool model_outfits_from_located(const LocatorResult& located, ModelOutfitsHook& out)
{
    if (!located.ok)
        return false;
    const auto outfits = located.rva("outfits");
    const auto outfit_id = located.rva("outfit_id");
    const auto request = located.rva("request");
    if (!outfits.has_value() || !outfit_id.has_value() || !request.has_value())
        return false;
    ModelOutfitsHook hook{};
    hook.outfits = *outfits;
    hook.outfit_id = *outfit_id;
    hook.request = *request;
    out = std::move(hook);
    return true;
}

} // namespace vise::core
