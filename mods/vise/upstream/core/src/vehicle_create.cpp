#include <vise/vehicle_create.hpp>

#include <bit>
#include <cmath>
#include <limits>
#include <utility>

namespace vise::core {
namespace {

struct SubmitCall {
    uint32_t (VISE_GAME_CALL *fn)(VehicleCreateRequest*, const void*, int32_t*) = nullptr;
    VehicleCreateRequest* request = nullptr;
    uint32_t id = vehicle_create_no_request;
    int32_t status = 0;
};

void submit_thunk(void* user)
{
    auto& call = *static_cast<SubmitCall*>(user);
    // No callbacks: the game reads 12 pointers, all null.
    alignas(16) uintptr_t callbacks[vehicle_create_callback_bytes / sizeof(uintptr_t)]{};
    call.status = 0;
    call.id = call.fn(call.request, callbacks, &call.status);
}

// The request for a plain vehicle of `model`, as the game's own create
// requests have it.
void fill_request(VehicleCreateRequest& r, uint64_t model, float x, float y, float z,
                  float heading) noexcept
{
    r.model = model;
    r.region = -1;
    r.position = {x, y, z, 0.0f};
    r.heading = heading;
    r.flags[0x3Au - 0x38u] = 1u;
    r.flags[0x45u - 0x38u] = 1u;
    r.placement_radius = 3.0f;
    r.mod_capacity = 9u;
    r.mods = r.inline_mods;
    r.source_index = -1;
}

} // namespace

bool resolve_vehicle_create(const VehicleCreateHook& hook, uint64_t image_base,
                            uint32_t image_size, VehicleCreateGame& out) noexcept
{
    if (image_base == 0u || hook.submit == 0u || hook.submit >= image_size)
        return false;
    if (hook.submit > std::numeric_limits<uint64_t>::max() - image_base)
        return false;
    const uint64_t address = image_base + hook.submit;
    if (address > std::numeric_limits<uintptr_t>::max())
        return false;
    VehicleCreateGame game{};
    game.submit = reinterpret_cast<decltype(game.submit)>(static_cast<uintptr_t>(address));
    out = game;
    return true;
}

vise_status_t vehicle_create_native(void* user, NativeCallContext& ctx) noexcept
{
    auto* const native = static_cast<VehicleCreateNative*>(user);
    if (!native || !native->thread_ready || !native->game.submit)
        return VISE_ERR_INTERNAL;
    if (native->disabled.load(std::memory_order_acquire))
        return VISE_ERR_UNAVAILABLE;
    if (ctx.arg_count != vehicle_create_native_args)
        return VISE_ERR_INVALID_ARG;

    uint64_t model = ctx.arg_u64(0);
    const uint64_t xy = ctx.arg_u64(1);
    const float x = std::bit_cast<float>(static_cast<uint32_t>(xy));
    const float y = std::bit_cast<float>(static_cast<uint32_t>(xy >> 32u));
    const float z = std::bit_cast<float>(static_cast<uint32_t>(ctx.arg_u64(2)));
    const float heading = ctx.arg_f32(3);
    if (model == 0u || !std::isfinite(x) || !std::isfinite(y) || !std::isfinite(z) ||
        !std::isfinite(heading))
        return VISE_ERR_INVALID_ARG;
    if (!native->thread_ready())
        return VISE_ERR_UNAVAILABLE;

    if (native->interceptor) {
        SpawnRequest req{};
        req.kind = SpawnKind::vehicle;
        req.source = SpawnSource::vise_native;
        req.model_hash = model;
        req.x = x;
        req.y = y;
        req.z = z;
        req.heading = heading;
        const SpawnDecision decision = native->interceptor->evaluate(req);
        if (decision.action == SpawnAction::block) {
            ctx.set_return_i32(-1);
            return VISE_OK;
        }
        if (decision.action == SpawnAction::replace && decision.model_hash != 0u) {
            model = decision.model_hash;
        }
    }

    SpawnInterceptor::ScopedBypass game_hook_bypass;
    VehicleCreateRequest request{};
    fill_request(request, model, x, y, z, heading);
    SubmitCall call{native->game.submit, &request, vehicle_create_no_request, 0};
    const FaultReport report = invoke_guarded(submit_thunk, &call);
    if (report.faulted) {
        native->disabled.store(true, std::memory_order_release);
        if (native->on_fault)
            native->on_fault(reinterpret_cast<const void*>(native->game.submit), report);
        return VISE_ERR_INTERNAL;
    }
    int32_t result = -1;
    if (call.status == vehicle_create_status_taken && call.id != vehicle_create_no_request)
        result = 1;
    else if (call.status == vehicle_create_status_busy && call.id == vehicle_create_no_request)
        result = 0;
    ctx.set_return_i32(result);
    return VISE_OK;
}

bool vehicle_create_from_located(const LocatorResult& located, VehicleCreateHook& out)
{
    if (!located.ok)
        return false;
    const auto rva = located.rva("submit");
    if (!rva.has_value())
        return false;
    VehicleCreateHook hook{};
    hook.submit = *rva;
    out = std::move(hook);
    return true;
}

} // namespace vise::core
