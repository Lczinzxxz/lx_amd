#include <vise/vehicle_part_params.hpp>

#include <algorithm>
#include <array>
#include <bit>
#include <cmath>
#include <cstring>
#include <limits>

#ifdef _WIN32
#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#ifndef NOMINMAX
#define NOMINMAX
#endif
#include <windows.h>
#endif

namespace vise::core {
namespace {

constexpr uint32_t kMaxParamBuckets = 65536u;
constexpr uint32_t kMaxChainLength = 64u;
constexpr uint32_t kMaxArchetypeParts = 4096u;
constexpr std::size_t kMaxParamEntries = 8192u;
constexpr uintptr_t kMinValidPtr = 0x10000u;
constexpr uintptr_t kHeaderTypeMask = 0x0000FFFFFFFFFFFFull;

struct GuardedMemcpyArgs {
    void* dst = nullptr;
    const void* src = nullptr;
    std::size_t size = 0u;
};

void guarded_memcpy_thunk(void* user)
{
    auto& args = *static_cast<GuardedMemcpyArgs*>(user);
    std::memcpy(args.dst, args.src, args.size);
}

#ifdef _WIN32
bool range_has_protection(uintptr_t addr, std::size_t size, DWORD required_mask) noexcept
{
    if (addr < kMinValidPtr || size == 0u ||
        addr > std::numeric_limits<uintptr_t>::max() - size) {
        return false;
    }
    uintptr_t cursor = addr;
    const uintptr_t end = addr + size;
    while (cursor < end) {
        MEMORY_BASIC_INFORMATION mbi{};
        if (!::VirtualQuery(reinterpret_cast<const void*>(cursor), &mbi, sizeof(mbi)))
            return false;
        if (mbi.State != MEM_COMMIT || (mbi.Protect & (PAGE_GUARD | PAGE_NOACCESS)) != 0u ||
            (mbi.Protect & required_mask) == 0u) {
            return false;
        }
        const uintptr_t region_end =
            reinterpret_cast<uintptr_t>(mbi.BaseAddress) + mbi.RegionSize;
        if (region_end <= cursor)
            return false;
        cursor = region_end;
    }
    return true;
}
#endif

template <typename T>
bool read_val(VehiclePartMemoryReadFn fn, uintptr_t addr, T& out) noexcept
{
    return fn && fn(addr, &out, sizeof(T));
}

template <typename T>
bool write_val(VehiclePartMemoryWriteFn fn, uintptr_t addr, const T& value) noexcept
{
    return fn && fn(addr, &value, sizeof(T));
}

VehiclePartMemoryReadFn effective_read(const VehiclePartParamsNative& state) noexcept
{
    return state.read_bytes ? state.read_bytes : &default_vehicle_part_read;
}

VehiclePartMemoryWriteFn effective_write(const VehiclePartParamsNative& state) noexcept
{
    return state.write_bytes ? state.write_bytes : &default_vehicle_part_write;
}

struct ResolveVehicleCall {
    uintptr_t (VISE_GAME_CALL *fn)(const uint64_t*) = nullptr;
    const uint64_t* handle = nullptr;
    uintptr_t result = 0u;
};

void resolve_vehicle_thunk(void* user)
{
    auto& call = *static_cast<ResolveVehicleCall*>(user);
    call.result = call.fn(call.handle);
}

struct GetArchetypeCall {
    uintptr_t (VISE_GAME_CALL *fn)(uintptr_t) = nullptr;
    uintptr_t vehicle_ptr = 0u;
    uintptr_t result = 0u;
};

void get_archetype_thunk(void* user)
{
    auto& call = *static_cast<GetArchetypeCall*>(user);
    call.result = call.fn(call.vehicle_ptr);
}

bool valid_handle_args(const NativeCallContext& ctx, uint64_t& lo, uint64_t& hi) noexcept
{
    if (ctx.arg_count < 2u)
        return false;
    lo = ctx.args[0];
    hi = ctx.args[1];
    return lo != 0u || hi != 0u;
}

bool ready_for_call(const VehiclePartParamsNative* state) noexcept
{
    if (!state || state->disabled.load(std::memory_order_acquire) || !state->natives)
        return false;
    if (state->thread_ready && !state->thread_ready())
        return false;
    return true;
}

bool tag_matches_kind(VehiclePartParamTag actual, VehiclePartParamTag expected) noexcept
{
    if (expected == VehiclePartParamTag::i32) {
        return actual == VehiclePartParamTag::i32 || actual == VehiclePartParamTag::u32;
    }
    return actual == expected;
}

bool box_type_matches(const VehiclePartParamsNative& state,
                      uintptr_t box_addr,
                      VehiclePartParamTag expected) noexcept
{
    const auto reader = effective_read(state);
    uintptr_t type_addr = 0u;
    switch (expected) {
    case VehiclePartParamTag::boolean:
        type_addr = state.type_obj_bool_addr;
        break;
    case VehiclePartParamTag::f32:
        type_addr = state.type_obj_f32_addr;
        break;
    case VehiclePartParamTag::u32:
    case VehiclePartParamTag::i32:
        type_addr = state.type_obj_int_addr;
        break;
    case VehiclePartParamTag::unknown:
        return false;
    }
    if (type_addr == 0u)
        return true;

    uintptr_t header_word = 0u;
    if (!read_val(reader, box_addr, header_word))
        return false;
    const uintptr_t header_ptr = header_word & kHeaderTypeMask;
    if (header_ptr == (type_addr & kHeaderTypeMask))
        return true;
    uintptr_t indirect_type = 0u;
    if (read_val(reader, type_addr, indirect_type) && indirect_type >= kMinValidPtr &&
        header_ptr == (indirect_type & kHeaderTypeMask)) {
        return true;
    }
    return false;
}

bool verify_param_type(const VehiclePartParamsNative& state,
                       uint32_t param_id,
                       uintptr_t box_addr,
                       VehiclePartParamTag expected) noexcept
{
    const auto reader = effective_read(state);
    if (state.param_map_buckets_addr != 0u && state.param_map_count_addr != 0u) {
        uint32_t bucket_count = 0u;
        if (read_val(reader, state.param_map_count_addr, bucket_count) && bucket_count > 0u) {
            VehiclePartParamTag actual = VehiclePartParamTag::unknown;
            if (!lookup_vehicle_param_tag(state.param_map_buckets_addr, state.param_map_count_addr,
                                          param_id, reader, actual)) {
                return false;
            }
            return tag_matches_kind(actual, expected);
        }
    }
    return box_type_matches(state, box_addr, expected);
}

bool call_game_get_part_param(VehiclePartParamsNative& state,
                              uint64_t veh_lo,
                              uint64_t veh_hi,
                              uint32_t part_id,
                              uint32_t param_id,
                              uintptr_t& out_box) noexcept
{
    out_box = 0u;
    NativeCallContext call{};
    call.push_u64(veh_lo);
    call.push_u64(veh_hi);
    call.push_i32(static_cast<int32_t>(part_id));
    call.push_u64(param_id);
    if (state.natives->invoke(vehicle_part_param_get_hash, call) != VISE_OK)
        return false;
    out_box = static_cast<uintptr_t>(call.return_u64());
    return out_box >= kMinValidPtr;
}

bool call_game_set_part_param(VehiclePartParamsNative& state,
                              uint64_t veh_lo,
                              uint64_t veh_hi,
                              uint32_t part_id,
                              uint32_t param_id,
                              uintptr_t box_addr) noexcept
{
    NativeCallContext call{};
    call.push_u64(veh_lo);
    call.push_u64(veh_hi);
    call.push_u64(part_id);
    call.push_u64(param_id);
    call.push_u64(static_cast<uint64_t>(box_addr));
    if (state.natives->invoke(vehicle_part_param_set_hash, call) != VISE_OK)
        return false;
    return call.return_u64() != 0u;
}

bool resolve_vehicle_archetype(VehiclePartParamsNative& state,
                               uint64_t veh_lo,
                               uint64_t veh_hi,
                               uintptr_t& out_archetype) noexcept
{
    out_archetype = 0u;
    if (!state.resolve_vehicle || !state.get_archetype)
        return false;
    alignas(16) const uint64_t handle[2]{veh_lo, veh_hi};
    ResolveVehicleCall rcall{state.resolve_vehicle, handle, 0u};
    const FaultReport rreport = invoke_guarded(resolve_vehicle_thunk, &rcall);
    if (rreport.faulted) {
        if (state.on_fault)
            state.on_fault("resolve_vehicle", reinterpret_cast<const void*>(state.resolve_vehicle), rreport);
        state.disabled.store(true, std::memory_order_release);
        return false;
    }
    if (rcall.result < kMinValidPtr)
        return false;

    GetArchetypeCall acall{state.get_archetype, rcall.result, 0u};
    const FaultReport areport = invoke_guarded(get_archetype_thunk, &acall);
    if (areport.faulted) {
        if (state.on_fault)
            state.on_fault("get_archetype", reinterpret_cast<const void*>(state.get_archetype), areport);
        state.disabled.store(true, std::memory_order_release);
        return false;
    }
    if (acall.result < kMinValidPtr)
        return false;
    out_archetype = acall.result;
    return true;
}

vise_status_t get_param_f32_native(void* user, NativeCallContext& ctx) noexcept
{
    ctx.set_return_u64(0u, 0u);
    ctx.set_return_f32(0.0f, 1u);
    auto* const state = static_cast<VehiclePartParamsNative*>(user);
    if (!ready_for_call(state))
        return VISE_ERR_UNAVAILABLE;
    uint64_t veh_lo = 0u, veh_hi = 0u;
    if (!valid_handle_args(ctx, veh_lo, veh_hi) || ctx.arg_count < 4u)
        return VISE_OK;
    const uint32_t part_id = static_cast<uint32_t>(ctx.args[2]);
    const uint32_t param_id = static_cast<uint32_t>(ctx.args[3]);
    if (part_id == 0u || param_id == 0u)
        return VISE_OK;

    uintptr_t box = 0u;
    if (!call_game_get_part_param(*state, veh_lo, veh_hi, part_id, param_id, box))
        return VISE_OK;
    if (!verify_param_type(*state, param_id, box, VehiclePartParamTag::f32))
        return VISE_OK;
    float value = 0.0f;
    if (!read_val(effective_read(*state), box + vehicle_part_box_payload_offset, value))
        return VISE_OK;
    ctx.set_return_u64(1u, 0u);
    ctx.set_return_f32(value, 1u);
    return VISE_OK;
}

vise_status_t set_param_f32_native(void* user, NativeCallContext& ctx) noexcept
{
    ctx.set_return_u64(0u);
    auto* const state = static_cast<VehiclePartParamsNative*>(user);
    if (!ready_for_call(state))
        return VISE_ERR_UNAVAILABLE;
    uint64_t veh_lo = 0u, veh_hi = 0u;
    if (!valid_handle_args(ctx, veh_lo, veh_hi) || ctx.arg_count < 5u)
        return VISE_OK;
    const uint32_t part_id = static_cast<uint32_t>(ctx.args[2]);
    const uint32_t param_id = static_cast<uint32_t>(ctx.args[3]);
    const float value = std::bit_cast<float>(static_cast<uint32_t>(ctx.args[4]));
    if (part_id == 0u || param_id == 0u || !std::isfinite(value))
        return VISE_OK;

    uintptr_t box = 0u;
    if (!call_game_get_part_param(*state, veh_lo, veh_hi, part_id, param_id, box))
        return VISE_OK;
    if (!verify_param_type(*state, param_id, box, VehiclePartParamTag::f32))
        return VISE_OK;
    if (!write_val(effective_write(*state), box + vehicle_part_box_payload_offset, value))
        return VISE_OK;
    ctx.set_return_u64(
        call_game_set_part_param(*state, veh_lo, veh_hi, part_id, param_id, box) ? 1u : 0u);
    return VISE_OK;
}

vise_status_t get_param_i32_native(void* user, NativeCallContext& ctx) noexcept
{
    ctx.set_return_u64(0u, 0u);
    ctx.set_return_i32(0, 1u);
    auto* const state = static_cast<VehiclePartParamsNative*>(user);
    if (!ready_for_call(state))
        return VISE_ERR_UNAVAILABLE;
    uint64_t veh_lo = 0u, veh_hi = 0u;
    if (!valid_handle_args(ctx, veh_lo, veh_hi) || ctx.arg_count < 4u)
        return VISE_OK;
    const uint32_t part_id = static_cast<uint32_t>(ctx.args[2]);
    const uint32_t param_id = static_cast<uint32_t>(ctx.args[3]);
    if (part_id == 0u || param_id == 0u)
        return VISE_OK;

    uintptr_t box = 0u;
    if (!call_game_get_part_param(*state, veh_lo, veh_hi, part_id, param_id, box))
        return VISE_OK;
    if (!verify_param_type(*state, param_id, box, VehiclePartParamTag::i32))
        return VISE_OK;
    int32_t value = 0;
    if (!read_val(effective_read(*state), box + vehicle_part_box_payload_offset, value))
        return VISE_OK;
    ctx.set_return_u64(1u, 0u);
    ctx.set_return_i32(value, 1u);
    return VISE_OK;
}

vise_status_t set_param_i32_native(void* user, NativeCallContext& ctx) noexcept
{
    ctx.set_return_u64(0u);
    auto* const state = static_cast<VehiclePartParamsNative*>(user);
    if (!ready_for_call(state))
        return VISE_ERR_UNAVAILABLE;
    uint64_t veh_lo = 0u, veh_hi = 0u;
    if (!valid_handle_args(ctx, veh_lo, veh_hi) || ctx.arg_count < 5u)
        return VISE_OK;
    const uint32_t part_id = static_cast<uint32_t>(ctx.args[2]);
    const uint32_t param_id = static_cast<uint32_t>(ctx.args[3]);
    const int32_t value = static_cast<int32_t>(ctx.args[4]);
    if (part_id == 0u || param_id == 0u)
        return VISE_OK;

    uintptr_t box = 0u;
    if (!call_game_get_part_param(*state, veh_lo, veh_hi, part_id, param_id, box))
        return VISE_OK;
    if (!verify_param_type(*state, param_id, box, VehiclePartParamTag::i32))
        return VISE_OK;
    if (!write_val(effective_write(*state), box + vehicle_part_box_payload_offset, value))
        return VISE_OK;
    ctx.set_return_u64(
        call_game_set_part_param(*state, veh_lo, veh_hi, part_id, param_id, box) ? 1u : 0u);
    return VISE_OK;
}

vise_status_t get_param_bool_native(void* user, NativeCallContext& ctx) noexcept
{
    ctx.set_return_u64(0u, 0u);
    ctx.set_return_u64(0u, 1u);
    auto* const state = static_cast<VehiclePartParamsNative*>(user);
    if (!ready_for_call(state))
        return VISE_ERR_UNAVAILABLE;
    uint64_t veh_lo = 0u, veh_hi = 0u;
    if (!valid_handle_args(ctx, veh_lo, veh_hi) || ctx.arg_count < 4u)
        return VISE_OK;
    const uint32_t part_id = static_cast<uint32_t>(ctx.args[2]);
    const uint32_t param_id = static_cast<uint32_t>(ctx.args[3]);
    if (part_id == 0u || param_id == 0u)
        return VISE_OK;

    uintptr_t box = 0u;
    if (!call_game_get_part_param(*state, veh_lo, veh_hi, part_id, param_id, box))
        return VISE_OK;
    if (!verify_param_type(*state, param_id, box, VehiclePartParamTag::boolean))
        return VISE_OK;
    uint8_t value = 0u;
    if (!read_val(effective_read(*state), box + vehicle_part_box_payload_offset, value))
        return VISE_OK;
    ctx.set_return_u64(1u, 0u);
    ctx.set_return_u64(value != 0u ? 1u : 0u, 1u);
    return VISE_OK;
}

vise_status_t set_param_bool_native(void* user, NativeCallContext& ctx) noexcept
{
    ctx.set_return_u64(0u);
    auto* const state = static_cast<VehiclePartParamsNative*>(user);
    if (!ready_for_call(state))
        return VISE_ERR_UNAVAILABLE;
    uint64_t veh_lo = 0u, veh_hi = 0u;
    if (!valid_handle_args(ctx, veh_lo, veh_hi) || ctx.arg_count < 5u)
        return VISE_OK;
    const uint32_t part_id = static_cast<uint32_t>(ctx.args[2]);
    const uint32_t param_id = static_cast<uint32_t>(ctx.args[3]);
    const uint8_t value = (ctx.args[4] != 0u) ? 1u : 0u;
    if (part_id == 0u || param_id == 0u)
        return VISE_OK;

    uintptr_t box = 0u;
    if (!call_game_get_part_param(*state, veh_lo, veh_hi, part_id, param_id, box))
        return VISE_OK;
    if (!verify_param_type(*state, param_id, box, VehiclePartParamTag::boolean))
        return VISE_OK;
    if (!write_val(effective_write(*state), box + vehicle_part_box_payload_offset, value))
        return VISE_OK;
    ctx.set_return_u64(
        call_game_set_part_param(*state, veh_lo, veh_hi, part_id, param_id, box) ? 1u : 0u);
    return VISE_OK;
}

vise_status_t reset_param_native(void* user, NativeCallContext& ctx) noexcept
{
    ctx.set_return_u64(0u);
    auto* const state = static_cast<VehiclePartParamsNative*>(user);
    if (!ready_for_call(state))
        return VISE_ERR_UNAVAILABLE;
    uint64_t veh_lo = 0u, veh_hi = 0u;
    if (!valid_handle_args(ctx, veh_lo, veh_hi) || ctx.arg_count < 4u)
        return VISE_OK;
    const uint32_t part_id = static_cast<uint32_t>(ctx.args[2]);
    const uint32_t param_id = static_cast<uint32_t>(ctx.args[3]);
    if (part_id == 0u || param_id == 0u)
        return VISE_OK;

    NativeCallContext call{};
    call.push_u64(veh_lo);
    call.push_u64(veh_hi);
    call.push_u64(part_id);
    call.push_u64(param_id);
    if (state->natives->invoke(vehicle_part_param_default_hash, call) != VISE_OK)
        return VISE_OK;
    ctx.set_return_u64(call.return_u64() != 0u ? 1u : 0u);
    return VISE_OK;
}

vise_status_t get_part_count_native(void* user, NativeCallContext& ctx) noexcept
{
    ctx.set_return_i32(-1);
    auto* const state = static_cast<VehiclePartParamsNative*>(user);
    if (!ready_for_call(state))
        return VISE_ERR_UNAVAILABLE;
    uint64_t veh_lo = 0u, veh_hi = 0u;
    if (!valid_handle_args(ctx, veh_lo, veh_hi))
        return VISE_OK;
    uintptr_t archetype = 0u;
    if (!resolve_vehicle_archetype(*state, veh_lo, veh_hi, archetype))
        return VISE_OK;
    uint32_t count = 0u;
    if (!read_val(effective_read(*state), archetype + vehicle_archetype_part_count_offset, count) ||
        count > kMaxArchetypeParts) {
        return VISE_OK;
    }
    ctx.set_return_i32(static_cast<int32_t>(count));
    return VISE_OK;
}

vise_status_t get_part_id_at_native(void* user, NativeCallContext& ctx) noexcept
{
    ctx.set_return_u64(0u);
    auto* const state = static_cast<VehiclePartParamsNative*>(user);
    if (!ready_for_call(state))
        return VISE_ERR_UNAVAILABLE;
    uint64_t veh_lo = 0u, veh_hi = 0u;
    if (!valid_handle_args(ctx, veh_lo, veh_hi) || ctx.arg_count < 3u)
        return VISE_OK;
    const int32_t index = static_cast<int32_t>(ctx.args[2]);
    if (index < 0)
        return VISE_OK;
    uintptr_t archetype = 0u;
    if (!resolve_vehicle_archetype(*state, veh_lo, veh_hi, archetype))
        return VISE_OK;

    const auto reader = effective_read(*state);
    uint32_t count = 0u;
    uintptr_t array_addr = 0u;
    if (!read_val(reader, archetype + vehicle_archetype_part_count_offset, count) ||
        count > kMaxArchetypeParts || static_cast<uint32_t>(index) >= count ||
        !read_val(reader, archetype + vehicle_archetype_part_array_offset, array_addr) ||
        array_addr < kMinValidPtr) {
        return VISE_OK;
    }
    uintptr_t key_ptr = 0u;
    uint32_t part_id = 0u;
    const uintptr_t record_addr =
        array_addr + static_cast<uintptr_t>(index) * vehicle_archetype_part_stride;
    if (!read_val(reader, record_addr, key_ptr) || key_ptr < kMinValidPtr ||
        !read_val(reader, key_ptr, part_id)) {
        return VISE_OK;
    }
    ctx.set_return_u64(part_id);
    return VISE_OK;
}

vise_status_t get_param_count_native(void* user, NativeCallContext& ctx) noexcept
{
    ctx.set_return_i32(-1);
    auto* const state = static_cast<VehiclePartParamsNative*>(user);
    if (!ready_for_call(state))
        return VISE_ERR_UNAVAILABLE;
    if (state->param_map_buckets_addr == 0u || state->param_map_count_addr == 0u)
        return VISE_OK;
    try {
        std::vector<VehicleParamEntry> entries;
        if (!enumerate_vehicle_params(state->param_map_buckets_addr, state->param_map_count_addr,
                                      effective_read(*state), entries, kMaxParamEntries)) {
            return VISE_OK;
        }
        ctx.set_return_i32(static_cast<int32_t>(entries.size()));
    } catch (...) {
        return VISE_ERR_OUT_OF_MEMORY;
    }
    return VISE_OK;
}

vise_status_t get_param_at_native(void* user, NativeCallContext& ctx) noexcept
{
    ctx.set_return_u64(0u, 0u);
    ctx.set_return_i32(0, 1u);
    auto* const state = static_cast<VehiclePartParamsNative*>(user);
    if (!ready_for_call(state))
        return VISE_ERR_UNAVAILABLE;
    if (ctx.arg_count < 1u || state->param_map_buckets_addr == 0u || state->param_map_count_addr == 0u)
        return VISE_OK;
    const int32_t index = static_cast<int32_t>(ctx.args[0]);
    if (index < 0)
        return VISE_OK;
    try {
        std::vector<VehicleParamEntry> entries;
        if (!enumerate_vehicle_params(state->param_map_buckets_addr, state->param_map_count_addr,
                                      effective_read(*state), entries, kMaxParamEntries)) {
            return VISE_OK;
        }
        if (static_cast<std::size_t>(index) >= entries.size())
            return VISE_OK;
        const VehicleParamEntry& e = entries[static_cast<std::size_t>(index)];
        ctx.set_return_u64(e.param_hash, 0u);
        ctx.set_return_i32(static_cast<int32_t>(e.tag), 1u);
    } catch (...) {
        return VISE_ERR_OUT_OF_MEMORY;
    }
    return VISE_OK;
}

} // namespace

VehiclePartParamTag decode_vehicle_part_param_tag(uint32_t descriptor_word) noexcept
{
    // Matches `shl eax, 28; sar eax, 28` in 0x05AD7540 / 0x02B7B1E0 (low signed nibble).
    const int32_t signed_nibble = static_cast<int32_t>(descriptor_word << 28u) >> 28;
    switch (signed_nibble) {
    case 1:
        return VehiclePartParamTag::boolean;
    case 2:
        return VehiclePartParamTag::f32;
    case 3:
        return VehiclePartParamTag::u32;
    case 4:
        return VehiclePartParamTag::i32;
    default:
        return VehiclePartParamTag::unknown;
    }
}

bool vehicle_resolve_prologue_matches(const uint8_t* code, std::size_t len) noexcept
{
    static constexpr uint8_t kSig[] = {
        0x56, 0x48, 0x83, 0xEC, 0x20, 0xE8, 0x76, 0x22, 0x70, 0xFF, 0x48, 0x85};
    if (!code || len < sizeof(kSig))
        return false;
    return std::memcmp(code, kSig, sizeof(kSig)) == 0;
}

bool default_vehicle_part_read(uintptr_t addr, void* dst, std::size_t size) noexcept
{
    if (!dst || size == 0u || addr < kMinValidPtr)
        return false;
#ifdef _WIN32
    constexpr DWORD kReadMask = PAGE_READONLY | PAGE_READWRITE | PAGE_WRITECOPY |
                                PAGE_EXECUTE_READ | PAGE_EXECUTE_READWRITE |
                                PAGE_EXECUTE_WRITECOPY;
    if (!range_has_protection(addr, size, kReadMask))
        return false;
#endif
    GuardedMemcpyArgs args{dst, reinterpret_cast<const void*>(addr), size};
    return !invoke_guarded(guarded_memcpy_thunk, &args).faulted;
}

bool default_vehicle_part_write(uintptr_t addr, const void* src, std::size_t size) noexcept
{
    if (!src || size == 0u || addr < kMinValidPtr)
        return false;
#ifdef _WIN32
    constexpr DWORD kWriteMask =
        PAGE_READWRITE | PAGE_WRITECOPY | PAGE_EXECUTE_READWRITE | PAGE_EXECUTE_WRITECOPY;
    if (!range_has_protection(addr, size, kWriteMask))
        return false;
#endif
    GuardedMemcpyArgs args{reinterpret_cast<void*>(addr), src, size};
    return !invoke_guarded(guarded_memcpy_thunk, &args).faulted;
}

bool lookup_vehicle_param_tag(uintptr_t buckets_addr,
                              uintptr_t count_addr,
                              uint32_t param_hash,
                              VehiclePartMemoryReadFn read_fn,
                              VehiclePartParamTag& out_tag) noexcept
{
    out_tag = VehiclePartParamTag::unknown;
    if (!read_fn || buckets_addr < kMinValidPtr || count_addr < kMinValidPtr || param_hash == 0u)
        return false;
    uint32_t bucket_count = 0u;
    uintptr_t buckets = 0u;
    if (!read_val(read_fn, count_addr, bucket_count) || bucket_count == 0u ||
        bucket_count > kMaxParamBuckets ||
        !read_val(read_fn, buckets_addr, buckets) || buckets < kMinValidPtr) {
        return false;
    }

    const uint32_t bucket = param_hash % bucket_count;
    uintptr_t node = 0u;
    if (!read_val(read_fn, buckets + static_cast<uintptr_t>(bucket) * sizeof(uintptr_t), node))
        return false;

    for (uint32_t step = 0u; step < kMaxChainLength && node >= kMinValidPtr; ++step) {
        uint32_t key = 0u;
        if (!read_val(read_fn, node + vehicle_param_node_key_offset, key))
            return false;
        if (key == param_hash) {
            uint32_t tag_word = 0u;
            const uintptr_t tag_addr =
                node + vehicle_param_node_descriptor_offset + vehicle_param_descriptor_tag_offset;
            if (!read_val(read_fn, tag_addr, tag_word))
                return false;
            out_tag = decode_vehicle_part_param_tag(tag_word);
            return out_tag != VehiclePartParamTag::unknown;
        }
        uintptr_t next = 0u;
        if (!read_val(read_fn, node + vehicle_param_node_next_offset, next))
            return false;
        node = next;
    }
    return false;
}

bool enumerate_vehicle_params(uintptr_t buckets_addr,
                              uintptr_t count_addr,
                              VehiclePartMemoryReadFn read_fn,
                              std::vector<VehicleParamEntry>& out,
                              std::size_t max_entries)
{
    out.clear();
    if (!read_fn || buckets_addr < kMinValidPtr || count_addr < kMinValidPtr)
        return false;
    uint32_t bucket_count = 0u;
    if (!read_val(read_fn, count_addr, bucket_count) || bucket_count > kMaxParamBuckets)
        return false;
    if (bucket_count == 0u)
        return true;
    uintptr_t buckets = 0u;
    if (!read_val(read_fn, buckets_addr, buckets) || buckets < kMinValidPtr)
        return false;

    const std::size_t cap = std::min(max_entries, kMaxParamEntries);
    for (uint32_t b = 0u; b < bucket_count && out.size() < cap; ++b) {
        uintptr_t node = 0u;
        if (!read_val(read_fn, buckets + static_cast<uintptr_t>(b) * sizeof(uintptr_t), node))
            return false;
        for (uint32_t step = 0u; step < kMaxChainLength && node >= kMinValidPtr && out.size() < cap;
             ++step) {
            uint32_t key = 0u;
            uint32_t tag_word = 0u;
            uintptr_t next = 0u;
            const uintptr_t tag_addr =
                node + vehicle_param_node_descriptor_offset + vehicle_param_descriptor_tag_offset;
            if (!read_val(read_fn, node + vehicle_param_node_key_offset, key) ||
                !read_val(read_fn, tag_addr, tag_word) ||
                !read_val(read_fn, node + vehicle_param_node_next_offset, next)) {
                return false;
            }
            if (key != 0u)
                out.push_back(VehicleParamEntry{key, decode_vehicle_part_param_tag(tag_word)});
            node = next;
        }
    }
    return true;
}

bool enumerate_vehicle_archetype_parts(uintptr_t archetype_addr,
                                       VehiclePartMemoryReadFn read_fn,
                                       std::vector<uint32_t>& out,
                                       std::size_t max_entries)
{
    out.clear();
    if (!read_fn || archetype_addr < kMinValidPtr)
        return false;
    uint32_t count = 0u;
    if (!read_val(read_fn, archetype_addr + vehicle_archetype_part_count_offset, count) ||
        count > kMaxArchetypeParts) {
        return false;
    }
    if (count == 0u)
        return true;
    uintptr_t array_addr = 0u;
    if (!read_val(read_fn, archetype_addr + vehicle_archetype_part_array_offset, array_addr) ||
        array_addr < kMinValidPtr) {
        return false;
    }
    const std::size_t limit = std::min<std::size_t>(count, max_entries);
    out.reserve(limit);
    for (std::size_t i = 0u; i < limit; ++i) {
        uintptr_t key_ptr = 0u;
        uint32_t part_id = 0u;
        const uintptr_t record_addr = array_addr + i * vehicle_archetype_part_stride;
        if (!read_val(read_fn, record_addr, key_ptr) || key_ptr < kMinValidPtr ||
            !read_val(read_fn, key_ptr, part_id)) {
            return false;
        }
        out.push_back(part_id);
    }
    return true;
}

vise_status_t register_vehicle_part_param_natives(NativeRegistry& registry,
                                                  VehiclePartParamsNative& state)
{
    struct Entry {
        uint64_t hash;
        NativeHandler fn;
        const char* name;
    };
    const std::array<Entry, 11> entries{{
        {get_vehicle_part_param_f32_hash, &get_param_f32_native, get_vehicle_part_param_f32_name},
        {set_vehicle_part_param_f32_hash, &set_param_f32_native, set_vehicle_part_param_f32_name},
        {get_vehicle_part_param_i32_hash, &get_param_i32_native, get_vehicle_part_param_i32_name},
        {set_vehicle_part_param_i32_hash, &set_param_i32_native, set_vehicle_part_param_i32_name},
        {get_vehicle_part_param_bool_hash, &get_param_bool_native, get_vehicle_part_param_bool_name},
        {set_vehicle_part_param_bool_hash, &set_param_bool_native, set_vehicle_part_param_bool_name},
        {reset_vehicle_part_param_hash, &reset_param_native, reset_vehicle_part_param_name},
        {get_vehicle_part_count_hash, &get_part_count_native, get_vehicle_part_count_name},
        {get_vehicle_part_id_at_hash, &get_part_id_at_native, get_vehicle_part_id_at_name},
        {get_vehicle_param_count_hash, &get_param_count_native, get_vehicle_param_count_name},
        {get_vehicle_param_at_hash, &get_param_at_native, get_vehicle_param_at_name},
    }};
    for (const auto& entry : entries) {
        const vise_status_t st = registry.register_native(entry.hash, entry.fn, &state, entry.name);
        if (st != VISE_OK)
            return st;
    }
    return VISE_OK;
}

} // namespace vise::core
