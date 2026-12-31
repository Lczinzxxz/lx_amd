#include <vise/gps_route.hpp>

#include <cstddef>
#include <cstring>

namespace vise::core {
namespace {

// Offsets in the params struct as PATH::_START_SCRIPTED_GPS_ROUTE reads it
// (1.0.2.1). Its 8-byte header is not read.
constexpr std::size_t kParamsSlot = 0x08u;
constexpr std::size_t kParamsColour = 0x1Cu;
constexpr std::size_t kParamsFlags = 0x20u;
constexpr std::size_t kParamsSettings = 0x28u;
constexpr std::size_t kParamsTarget = 0x30u;

// Only the type hash at +0x10 of a descriptor is read.
struct TypeDescriptor {
    uint64_t unread[2]{};
    uint64_t type_hash = 0u;
};

// The point is read with vmovaps at +0x08, so the object sits 8 bytes past a
// 16-byte boundary.
struct alignas(16) TargetStorage {
    uint64_t pad = 0u;
    const TypeDescriptor* header = nullptr;
    uint64_t point_lo = 0u;
    uint64_t point_hi = 0u;
    uint64_t entity_lo = 0u;
    uint64_t entity_hi = 0u;
};
static_assert(offsetof(TargetStorage, header) % 16u == 8u);
static_assert(offsetof(TargetStorage, point_lo) - offsetof(TargetStorage, header) == 0x08u);
static_assert(offsetof(TargetStorage, entity_lo) - offsetof(TargetStorage, header) == 0x18u);

struct BlipTarget {
    const TypeDescriptor* header = nullptr;
    int32_t blip = 0;
    uint32_t flags = 0u;
};
static_assert(offsetof(BlipTarget, blip) == 0x08u);
static_assert(offsetof(BlipTarget, flags) == 0x0Cu);

constexpr TypeDescriptor kPointOrEntity{{0u, 0u}, gps_route_target_point_or_entity_type};
constexpr TypeDescriptor kBlip{{0u, 0u}, gps_route_target_blip_type};

void put_u32(unsigned char* base, std::size_t offset, uint32_t value) noexcept
{
    std::memcpy(base + offset, &value, sizeof(value));
}

void put_ptr(unsigned char* base, std::size_t offset, const void* value) noexcept
{
    std::memcpy(base + offset, &value, sizeof(value));
}

bool call_with_struct(NativeRegistry& natives, uint64_t hash, const uint64_t* cell) noexcept
{
    NativeCallContext inner{};
    inner.push_ptr(cell);
    return natives.invoke(hash, inner) == VISE_OK;
}

// Fills the params from the call's slot, colour and flags and starts the route
// to `target`, a typed script object.
void start_route(NativeRegistry& natives, NativeCallContext& ctx, const void* target) noexcept
{
    const uint32_t slot = static_cast<uint32_t>(ctx.arg_i32(0));
    const uint32_t colour = static_cast<uint32_t>(ctx.arg_u64(1));
    const uint32_t flags = static_cast<uint32_t>(ctx.arg_u64(2));

    alignas(16) unsigned char params[0x40]{};
    const uint64_t cell = static_cast<uint64_t>(reinterpret_cast<std::uintptr_t>(params));

    // The init ORs flag bits into a zeroed struct and resets the slot to 0.
    if (!call_with_struct(natives, gps_route_init_params_hash, &cell)) {
        ctx.set_return_i32(0);
        return;
    }
    put_u32(params, kParamsSlot, slot);
    if (colour != 0u)
        put_u32(params, kParamsColour, colour);
    if (flags != 0u)
        put_u32(params, kParamsFlags, flags);
    put_ptr(params, kParamsSettings, nullptr);
    put_ptr(params, kParamsTarget, target);

    // The game's start native is void. Only the dispatch status is observable.
    const bool dispatched = call_with_struct(natives, gps_route_start_hash, &cell);
    ctx.set_return_i32(dispatched ? 1 : 0);
}

bool slot_in_range(const NativeCallContext& ctx) noexcept
{
    const int32_t slot = ctx.arg_i32(0);
    return slot >= 0 && slot <= 255;
}

} // namespace

vise_status_t gps_route_native(void* user, NativeCallContext& ctx) noexcept
{
    auto& native = *static_cast<GpsRouteNative*>(user);
    if (!native.natives)
        return VISE_ERR_UNAVAILABLE;
    if (ctx.arg_count < gps_route_native_args)
        return VISE_ERR_INVALID_ARG;
    if (!slot_in_range(ctx))
        return VISE_ERR_INVALID_ARG;

    TargetStorage target{};
    target.header = &kPointOrEntity;
    target.point_lo = ctx.arg_u64(3);
    target.point_hi = ctx.arg_u64(4) & 0xFFFFFFFFull;
    target.entity_lo = ctx.arg_u64(5);
    target.entity_hi = ctx.arg_u64(6);
    start_route(*native.natives, ctx, &target.header);
    return VISE_OK;
}

vise_status_t gps_route_to_blip_native(void* user, NativeCallContext& ctx) noexcept
{
    auto& native = *static_cast<GpsRouteNative*>(user);
    if (!native.natives)
        return VISE_ERR_UNAVAILABLE;
    if (ctx.arg_count < gps_route_to_blip_native_args)
        return VISE_ERR_INVALID_ARG;
    const int32_t blip = ctx.arg_i32(3);
    if (!slot_in_range(ctx) || blip == 0)
        return VISE_ERR_INVALID_ARG;

    const BlipTarget target{&kBlip, blip, gps_route_target_blip_flags};
    start_route(*native.natives, ctx, &target);
    return VISE_OK;
}

} // namespace vise::core
