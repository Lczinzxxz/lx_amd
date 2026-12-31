#include <vise/vehicle_handling_natives.hpp>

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
#elif defined(PENGVIN_NATIVE)
extern "C" {
bool pengvin_vise_memory_readable(std::uintptr_t at, std::size_t size) noexcept;
bool pengvin_vise_memory_writable(std::uintptr_t at, std::size_t size) noexcept;
}
#endif

namespace vise::core {
namespace {

constexpr uintptr_t kMinValidPtr = 0x10000u;
constexpr uint32_t kMaxComponentsPerEntity = 256u;
constexpr uint64_t kMaxComponentStride = 0x100000u;
constexpr std::size_t kComponentPoolSpanSize = 0x10u;

// Verified 1.0.2.1 vehicle handling & physics field table.
// Case-insensitive JOAAT32 hashes match vise.hash(); case-sensitive JOAAT32
// aliases match atLiteralStringHash / handling.meta field spellings.
constexpr std::array<VehicleHandlingFieldDesc, 18> kHandlingFields = {{
    {"fInitialDriveMaxFlatVel", 0xF4AD9F47u, 0x97148F7Fu,
     VehicleHandlingStorageKind::handling_data_f32, vehicle_ecs_comp_c10,
     static_cast<uint32_t>(vehicle_handling_max_flat_vel_offset), 0.1f, 300.0f},
    {"fMaxSpeedScale", 0x69D41173u, 0x540C40BAu,
     VehicleHandlingStorageKind::component_f32, vehicle_ecs_comp_c10,
     static_cast<uint32_t>(vehicle_c10_max_speed_scale_offset), 0.0f, 10.0f},
    {"fTopSpeedModifierPct", 0xC5135D47u, 0x8306BA84u,
     VehicleHandlingStorageKind::component_f32, vehicle_ecs_comp_c01,
     static_cast<uint32_t>(vehicle_c01_top_speed_pct_offset), -99.0f, 100.0f},
    {"fGravity", 0xA32079A6u, 0x7B49250Eu,
     VehicleHandlingStorageKind::component_f32, vehicle_ecs_comp_c01,
     static_cast<uint32_t>(vehicle_c01_gravity_offset), -100.0f, 100.0f},
    {"fDeformationScale", 0xC7B6A129u, 0xDA343A16u,
     VehicleHandlingStorageKind::component_f32, vehicle_ecs_comp_c01,
     static_cast<uint32_t>(vehicle_c01_deform_scale_offset), 0.0f, 10.0f},
    {"fCheatPowerIncrease", 0x8BF3CD78u, 0xEFAF5237u,
     VehicleHandlingStorageKind::cheat_power_f32, vehicle_ecs_comp_c0c,
     static_cast<uint32_t>(vehicle_c0c_cheat_power_offset), 0.1f, 20.0f},
    {"fCustomSpeedMult0", 0x4F14ACE9u, 0x02EA29A8u,
     VehicleHandlingStorageKind::custom_speed_mult, vehicle_ecs_comp_c11,
     static_cast<uint32_t>(vehicle_c11_custom_speed_mult0_offset), 0.0f, 10.0f},
    {"fCustomSpeedMult1", 0x3C528765u, 0xF053047Au,
     VehicleHandlingStorageKind::custom_speed_mult, vehicle_ecs_comp_c11,
     static_cast<uint32_t>(vehicle_c11_custom_speed_mult1_offset), 0.0f, 10.0f},
    {"fCustomSpeedMult2", 0xF4697790u, 0x1D2A5E28u,
     VehicleHandlingStorageKind::custom_speed_mult, vehicle_ecs_comp_c11,
     static_cast<uint32_t>(vehicle_c11_custom_speed_mult2_offset), 0.0f, 10.0f},
    {"fNitrousLevel", 0xA7726941u, 0x4C73100Cu,
     VehicleHandlingStorageKind::component_f32, vehicle_ecs_comp_c12,
     static_cast<uint32_t>(vehicle_c12_nitrous_level_offset), 0.0f, 10000.0f},
    {"fNitrousCapacity", 0xDCF98A34u, 0x72360CA7u,
     VehicleHandlingStorageKind::component_f32, vehicle_ecs_comp_c12,
     static_cast<uint32_t>(vehicle_c12_nitrous_capacity_offset), 0.0f, 10000.0f},
    {"fExteriorDirtLevel", 0xA27B84A8u, 0x75141F45u,
     VehicleHandlingStorageKind::component_f32, vehicle_ecs_comp_c16,
     static_cast<uint32_t>(vehicle_c16_exterior_dirt_offset), 0.0f, 1.0f},
    {"fInteriorDirtLevel", 0x28E04A93u, 0x571C354Cu,
     VehicleHandlingStorageKind::component_f32, vehicle_ecs_comp_c16,
     static_cast<uint32_t>(vehicle_c16_interior_dirt_offset), 0.0f, 1.0f},
    {"fPetrolTankHealthOverride", 0xEB31A771u, 0x47E8469Fu,
     VehicleHandlingStorageKind::component_f32, vehicle_ecs_comp_c2e,
     static_cast<uint32_t>(vehicle_c2e_petrol_health_override_offset), 0.0f, 10000.0f},
    {"fSuspensionHeightFL", 0x472E4DCBu, 0x594C6763u,
     VehicleHandlingStorageKind::wheel_height_f32, vehicle_ecs_comp_c32, 30u, -1.0f, 1.0f},
    {"fSuspensionHeightFR", 0xEFED9F47u, 0xA66C01A1u,
     VehicleHandlingStorageKind::wheel_height_f32, vehicle_ecs_comp_c32, 31u, -1.0f, 1.0f},
    {"fSuspensionHeightLR", 0x1E61EC83u, 0xCAE7516Fu,
     VehicleHandlingStorageKind::wheel_height_f32, vehicle_ecs_comp_c32, 32u, -1.0f, 1.0f},
    {"fSuspensionHeightRR", 0xF5CA94E9u, 0x2D17F8DFu,
     VehicleHandlingStorageKind::wheel_height_f32, vehicle_ecs_comp_c32, 33u, -1.0f, 1.0f},
}};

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
bool read_val(VehicleHandlingMemoryReadFn fn, uintptr_t addr, T& out) noexcept
{
    return fn && fn(addr, &out, sizeof(T));
}

template <typename T>
bool write_val(VehicleHandlingMemoryWriteFn fn, uintptr_t addr, const T& val) noexcept
{
    return fn && fn(addr, &val, sizeof(T));
}

VehicleHandlingMemoryReadFn effective_read(const VehicleHandlingNativesState& state) noexcept
{
    return state.read_bytes ? state.read_bytes : &default_vehicle_handling_read;
}

VehicleHandlingMemoryWriteFn effective_write(const VehicleHandlingNativesState& state) noexcept
{
    return state.write_bytes ? state.write_bytes : &default_vehicle_handling_write;
}

ModKitReadableFn effective_mod_kit_readable(const VehicleHandlingNativesState& state) noexcept
{
    return state.mod_kit_readable ? state.mod_kit_readable : &default_vehicle_handling_readable;
}

bool ready_for_call(const VehicleHandlingNativesState* state) noexcept
{
    if (!state || state->disabled.load(std::memory_order_acquire))
        return false;
    if (state->thread_ready && !state->thread_ready())
        return false;
    return true;
}

bool valid_handle_args(const NativeCallContext& ctx, uint64_t& lo, uint64_t& hi) noexcept
{
    if (ctx.arg_count < 2u)
        return false;
    lo = ctx.args[0];
    hi = ctx.args[1];
    return lo != 0u || hi != 0u;
}

void report_fault(VehicleHandlingNativesState& state,
                  const char* stage,
                  const void* target,
                  const FaultReport& report) noexcept
{
    if (state.on_fault)
        state.on_fault(stage, target, report);
    state.disabled.store(true, std::memory_order_release);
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

uintptr_t resolve_vehicle_ptr(VehicleHandlingNativesState& state,
                              uint64_t veh_lo,
                              uint64_t veh_hi) noexcept
{
    if (!state.resolve_vehicle)
        return 0u;
    alignas(16) const uint64_t handle[2]{veh_lo, veh_hi};
    ResolveVehicleCall call{state.resolve_vehicle, handle, 0u};
    const FaultReport report = invoke_guarded(resolve_vehicle_thunk, &call);
    if (report.faulted) {
        report_fault(state, "resolve_vehicle",
                     reinterpret_cast<const void*>(state.resolve_vehicle), report);
        return 0u;
    }
    return call.result >= kMinValidPtr ? call.result : 0u;
}

struct GetWheelCall {
    uintptr_t (VISE_GAME_CALL *fn)(void*, uint32_t) = nullptr;
    void* c32 = nullptr;
    uint32_t hierarchy_id = 0u;
    uintptr_t result = 0u;
};

void get_wheel_thunk(void* user)
{
    auto& call = *static_cast<GetWheelCall*>(user);
    call.result = call.fn(call.c32, call.hierarchy_id);
}

struct SetWheelHeightsCall {
    void (VISE_GAME_CALL *set_runtime)(uintptr_t, float) = nullptr;
    void (VISE_GAME_CALL *set_visual)(uintptr_t, float) = nullptr;
    uintptr_t runtime = 0u;
    uintptr_t visual = 0u;
    float height = 0.0f;
    float visual_total = 0.0f;
};

void set_wheel_heights_thunk(void* user)
{
    auto& call = *static_cast<SetWheelHeightsCall*>(user);
    call.set_runtime(call.runtime, call.height);
    call.set_visual(call.visual, call.visual_total);
}

struct ResolvedHandlingTarget {
    uintptr_t component_addr = 0u;
    uintptr_t target_addr = 0u;
    uintptr_t aux_addr = 0u;
    uintptr_t wheel_addr = 0u;
    uintptr_t wheel_runtime_addr = 0u;
    bool wheel_native_lowered = false;
};

bool resolve_wheel_target(VehicleHandlingNativesState& state,
                          uintptr_t veh_ptr,
                          uintptr_t c32_addr,
                          uint32_t hierarchy_id,
                          ResolvedHandlingTarget& out) noexcept
{
    const auto reader = effective_read(state);
    uint32_t c32_flags = 0u;
    uint32_t wheel_count = 0u;
    if (!read_val(reader, c32_addr + vehicle_c32_flags_offset, c32_flags) ||
        !read_val(reader, c32_addr + vehicle_c32_wheel_count_offset, wheel_count) ||
        wheel_count == 0u || wheel_count > vehicle_c32_hierarchy_count) {
        return false;
    }
    if (hierarchy_id < vehicle_c32_hierarchy_base ||
        hierarchy_id >= vehicle_c32_hierarchy_base + vehicle_c32_hierarchy_count) {
        return false;
    }

    uintptr_t wheel = 0u;
    if (state.get_wheel) {
        GetWheelCall wcall{state.get_wheel, reinterpret_cast<void*>(c32_addr), hierarchy_id, 0u};
        const FaultReport report = invoke_guarded(get_wheel_thunk, &wcall);
        if (report.faulted) {
            report_fault(state, "get_wheel", reinterpret_cast<const void*>(state.get_wheel), report);
            return false;
        }
        wheel = wcall.result;
    } else {
        uint8_t wheel_idx = 0xFFu;
        uintptr_t wheels_ptr = 0u;
        const std::size_t lut_index = static_cast<std::size_t>(hierarchy_id - vehicle_c32_hierarchy_base);
        if (!read_val(reader, c32_addr + vehicle_c32_hierarchy_lut_offset + lut_index, wheel_idx) ||
            wheel_idx >= wheel_count ||
            !read_val(reader, c32_addr + vehicle_c32_wheels_ptr_offset, wheels_ptr) ||
            wheels_ptr < kMinValidPtr) {
            return false;
        }
        if (!read_val(reader, wheels_ptr + static_cast<uintptr_t>(wheel_idx) * sizeof(uintptr_t), wheel))
            return false;
    }

    if (wheel < kMinValidPtr)
        return false;

    uintptr_t owner = 0u;
    uintptr_t runtime = 0u;
    if (!read_val(reader, wheel + vehicle_wheel_owner_offset, owner) || owner != veh_ptr ||
        !read_val(reader, wheel + vehicle_wheel_runtime_offset, runtime) || runtime < kMinValidPtr) {
        return false;
    }

    out.component_addr = c32_addr;
    out.target_addr = runtime + vehicle_wheel_runtime_height_offset;
    out.aux_addr = wheel;
    out.wheel_addr = wheel;
    out.wheel_runtime_addr = runtime;
    out.wheel_native_lowered = (c32_flags & 1u) != 0u;
    return true;
}

bool resolve_field_target(VehicleHandlingNativesState& state,
                          uintptr_t veh_ptr,
                          const VehicleHandlingFieldDesc& field,
                          ResolvedHandlingTarget& out) noexcept
{
    out = {};
    const auto reader = effective_read(state);
    const uintptr_t comp = resolve_vehicle_ecs_component(
        veh_ptr, field.component_id, state.ecs_components_per_entity_addr,
        state.ecs_index_table_addr, state.ecs_pools_addr, reader);
    if (comp < kMinValidPtr)
        return false;

    switch (field.kind) {
    case VehicleHandlingStorageKind::component_f32:
        out.component_addr = comp;
        out.target_addr = comp + field.field_offset;
        return true;

    case VehicleHandlingStorageKind::handling_data_f32: {
        uintptr_t handling_ptr = 0u;
        if (!read_val(reader, comp + vehicle_c10_handling_data_offset, handling_ptr) ||
            handling_ptr < kMinValidPtr) {
            return false;
        }
        out.component_addr = comp;
        out.target_addr = handling_ptr + field.field_offset;
        return true;
    }

    case VehicleHandlingStorageKind::cheat_power_f32:
        out.component_addr = comp;
        out.target_addr = comp + field.field_offset;
        out.aux_addr = comp + vehicle_c0c_cheat_power_active_offset;
        return true;

    case VehicleHandlingStorageKind::custom_speed_mult:
        out.component_addr = comp;
        out.target_addr = comp + field.field_offset;
        out.aux_addr = comp + vehicle_c11_custom_speed_flags_offset;
        return true;

    case VehicleHandlingStorageKind::wheel_height_f32:
        return resolve_wheel_target(state, veh_ptr, comp, field.field_offset, out);
    }
    return false;
}

bool read_resolved_field(const VehicleHandlingNativesState& state,
                         const VehicleHandlingFieldDesc& field,
                         const ResolvedHandlingTarget& target,
                         float& out_value,
                         float& out_raw_value,
                         uint8_t& out_aux,
                         bool& out_has_aux) noexcept
{
    out_value = 0.0f;
    out_raw_value = 0.0f;
    out_aux = 0u;
    out_has_aux = false;
    const auto reader = effective_read(state);

    float raw = 0.0f;
    if (!read_val(reader, target.target_addr, raw))
        return false;

    switch (field.kind) {
    case VehicleHandlingStorageKind::cheat_power_f32: {
        uint8_t active = 0u;
        if (!read_val(reader, target.aux_addr, active))
            return false;
        out_aux = active;
        out_has_aux = true;
        out_raw_value = std::isfinite(raw) ? raw : 0.0f;
        out_value = (active != 0u) ? (std::isfinite(raw) ? raw : 1.0f) : 1.0f;
        return true;
    }

    case VehicleHandlingStorageKind::custom_speed_mult: {
        uint8_t flags = 0u;
        if (!read_val(reader, target.aux_addr, flags) || !std::isfinite(raw))
            return false;
        out_aux = static_cast<uint8_t>(flags & vehicle_c11_custom_speed_enable_bit);
        out_has_aux = true;
        out_raw_value = raw;
        out_value = raw;
        return true;
    }

    case VehicleHandlingStorageKind::wheel_height_f32:
        if (!std::isfinite(raw) || std::fabs(raw) > 1.0f)
            return false;
        out_raw_value = raw;
        out_value = raw;
        return true;

    case VehicleHandlingStorageKind::component_f32:
    case VehicleHandlingStorageKind::handling_data_f32:
        if (!std::isfinite(raw))
            return false;
        out_raw_value = raw;
        out_value = raw;
        return true;
    }
    return false;
}

bool write_wheel_height(VehicleHandlingNativesState& state,
                        const ResolvedHandlingTarget& target,
                        float value) noexcept
{
    if (target.wheel_native_lowered || !state.set_wheel_runtime_height ||
        !state.set_wheel_visual_height) {
        return false;
    }
    const auto reader = effective_read(state);
    uintptr_t info = 0u;
    float authored = 0.0f;
    float secondary = 0.0f;
    if (!read_val(reader, target.wheel_runtime_addr + vehicle_wheel_runtime_info_offset, info) ||
        info < kMinValidPtr ||
        !read_val(reader, info + vehicle_wheel_info_authored_offset, authored) ||
        !std::isfinite(authored) ||
        !read_val(reader, target.wheel_runtime_addr + vehicle_wheel_runtime_secondary_offset, secondary) ||
        !std::isfinite(secondary)) {
        return false;
    }
    const float visual_total = authored + value + secondary;
    if (!std::isfinite(visual_total))
        return false;

    SetWheelHeightsCall call{
        state.set_wheel_runtime_height,
        state.set_wheel_visual_height,
        target.wheel_runtime_addr,
        target.wheel_addr + vehicle_wheel_visual_offset,
        value,
        visual_total,
    };
    const FaultReport report = invoke_guarded(set_wheel_heights_thunk, &call);
    if (report.faulted) {
        report_fault(state, "set_wheel_height",
                     reinterpret_cast<const void*>(state.set_wheel_runtime_height), report);
        return false;
    }
    return true;
}

bool call_cheat_power_native(VehicleHandlingNativesState& state,
                             uint64_t veh_lo,
                             uint64_t veh_hi,
                             float value) noexcept
{
    if (!state.natives || !state.natives->find(vehicle_set_cheat_power_increase_hash))
        return false;
    NativeCallContext call{};
    call.push_u64(veh_lo);
    call.push_u64(veh_hi);
    call.push_f32(value);
    return state.natives->invoke(vehicle_set_cheat_power_increase_hash, call) == VISE_OK;
}

bool write_resolved_field(VehicleHandlingNativesState& state,
                          uint64_t veh_lo,
                          uint64_t veh_hi,
                          const VehicleHandlingFieldDesc& field,
                          const ResolvedHandlingTarget& target,
                          float value) noexcept
{
    const auto writer = effective_write(state);
    const auto reader = effective_read(state);

    switch (field.kind) {
    case VehicleHandlingStorageKind::component_f32:
    case VehicleHandlingStorageKind::handling_data_f32:
        return write_val(writer, target.target_addr, value);

    case VehicleHandlingStorageKind::cheat_power_f32: {
        if (call_cheat_power_native(state, veh_lo, veh_hi, value))
            return true;
        const uint8_t active = 1u;
        return write_val(writer, target.target_addr, value) &&
               write_val(writer, target.aux_addr, active);
    }

    case VehicleHandlingStorageKind::custom_speed_mult: {
        uint8_t flags = 0u;
        if (!read_val(reader, target.aux_addr, flags))
            return false;
        if (!write_val(writer, target.target_addr, value))
            return false;
        const uint8_t next_flags = static_cast<uint8_t>(flags | vehicle_c11_custom_speed_enable_bit);
        return write_val(writer, target.aux_addr, next_flags);
    }

    case VehicleHandlingStorageKind::wheel_height_f32:
        return write_wheel_height(state, target, value);
    }
    return false;
}

bool restore_resolved_field(VehicleHandlingNativesState& state,
                            uint64_t veh_lo,
                            uint64_t veh_hi,
                            const VehicleHandlingFieldDesc& field,
                            const ResolvedHandlingTarget& target,
                            const VehicleHandlingOverrideEntry& entry,
                            bool restore_shared_aux_bit) noexcept
{
    const auto writer = effective_write(state);
    const auto reader = effective_read(state);

    switch (field.kind) {
    case VehicleHandlingStorageKind::component_f32:
    case VehicleHandlingStorageKind::handling_data_f32:
        return write_val(writer, target.target_addr, entry.stock_value);

    case VehicleHandlingStorageKind::cheat_power_f32: {
        if (entry.stock_aux != 0u) {
            if (call_cheat_power_native(state, veh_lo, veh_hi, entry.stock_value))
                return true;
            return write_val(writer, target.target_addr, entry.stock_value) &&
                   write_val(writer, target.aux_addr, entry.stock_aux);
        }
        return write_val(writer, target.target_addr, entry.stock_value) &&
               write_val(writer, target.aux_addr, static_cast<uint8_t>(0u));
    }

    case VehicleHandlingStorageKind::custom_speed_mult: {
        if (!write_val(writer, target.target_addr, entry.stock_value))
            return false;
        if (!restore_shared_aux_bit)
            return true;
        uint8_t flags = 0u;
        if (!read_val(reader, target.aux_addr, flags))
            return false;
        const uint8_t restored = static_cast<uint8_t>(
            (flags & static_cast<uint8_t>(~vehicle_c11_custom_speed_enable_bit)) |
            (entry.stock_aux & vehicle_c11_custom_speed_enable_bit));
        return write_val(writer, target.aux_addr, restored);
    }

    case VehicleHandlingStorageKind::wheel_height_f32:
        return write_wheel_height(state, target, entry.stock_value);
    }
    return false;
}

void prune_unused_aux_and_shared_locked(VehicleHandlingNativesState& state) noexcept
{
    for (auto it = state.shared_handling_stock.begin(); it != state.shared_handling_stock.end();) {
        const uintptr_t addr = it->first;
        bool in_use = false;
        for (const auto& veh : state.vehicle_overrides) {
            for (const auto& entry : veh.fields) {
                if (entry.target_addr == addr) {
                    in_use = true;
                    break;
                }
            }
            if (in_use)
                break;
        }
        if (!in_use)
            it = state.shared_handling_stock.erase(it);
        else
            ++it;
    }

    for (auto it = state.custom_speed_aux_stock.begin(); it != state.custom_speed_aux_stock.end();) {
        const uintptr_t addr = it->first;
        bool in_use = false;
        for (const auto& veh : state.vehicle_overrides) {
            for (const auto& entry : veh.fields) {
                if (entry.has_aux && entry.aux_addr == addr) {
                    in_use = true;
                    break;
                }
            }
            if (in_use)
                break;
        }
        if (!in_use)
            it = state.custom_speed_aux_stock.erase(it);
        else
            ++it;
    }
}

bool record_override_baseline(VehicleHandlingNativesState& state,
                              uintptr_t veh_ptr,
                              const VehicleHandlingFieldDesc& field,
                              const ResolvedHandlingTarget& target,
                              float raw_before,
                              uint8_t aux_before,
                              bool has_aux) noexcept
{
    try {
        std::lock_guard<std::mutex> guard(state.mutex);
        auto veh_it = std::find_if(
            state.vehicle_overrides.begin(), state.vehicle_overrides.end(),
            [veh_ptr](const VehicleHandlingVehicleRecord& r) { return r.vehicle_ptr == veh_ptr; });

        if (veh_it == state.vehicle_overrides.end()) {
            if (state.vehicle_overrides.size() >= kMaxTrackedHandlingVehicles) {
                auto oldest = std::min_element(
                    state.vehicle_overrides.begin(), state.vehicle_overrides.end(),
                    [](const VehicleHandlingVehicleRecord& a, const VehicleHandlingVehicleRecord& b) {
                        return a.touch_seq < b.touch_seq;
                    });
                if (oldest != state.vehicle_overrides.end()) {
                    state.vehicle_overrides.erase(oldest);
                    prune_unused_aux_and_shared_locked(state);
                }
            }
            state.vehicle_overrides.push_back(VehicleHandlingVehicleRecord{veh_ptr, state.next_seq++, {}});
            veh_it = std::prev(state.vehicle_overrides.end());
        } else {
            veh_it->touch_seq = state.next_seq++;
        }

        auto field_it = std::find_if(
            veh_it->fields.begin(), veh_it->fields.end(),
            [&field](const VehicleHandlingOverrideEntry& e) { return e.field_hash == field.hash_ci; });

        if (field_it != veh_it->fields.end()) {
            // If the live target address moved (e.g., component reallocated), refresh the baseline.
            if (field_it->target_addr == target.target_addr && field_it->aux_addr == target.aux_addr)
                return true;
            veh_it->fields.erase(field_it);
            prune_unused_aux_and_shared_locked(state);
        }

        float stock_val = raw_before;
        if (field.kind == VehicleHandlingStorageKind::handling_data_f32) {
            auto [it, inserted] = state.shared_handling_stock.emplace(target.target_addr, raw_before);
            stock_val = it->second;
            (void)inserted;
        }

        uint8_t stock_aux = aux_before;
        if (field.kind == VehicleHandlingStorageKind::custom_speed_mult && has_aux) {
            auto [it, inserted] = state.custom_speed_aux_stock.emplace(target.aux_addr, aux_before);
            stock_aux = it->second;
            (void)inserted;
        }

        veh_it->fields.push_back(VehicleHandlingOverrideEntry{
            field.hash_ci,
            target.target_addr,
            target.aux_addr,
            stock_val,
            stock_aux,
            has_aux,
        });
        return true;
    } catch (...) {
        return false;
    }
}

struct ReadFittedKitCall {
    const void* mod_component = nullptr;
    ModKitReadableFn readable = nullptr;
    void* readable_user = nullptr;
    uint32_t kit_hash = 0u;
    bool ok = false;
};

void read_fitted_kit_thunk(void* user)
{
    auto& call = *static_cast<ReadFittedKitCall*>(user);
    call.ok = read_fitted_mod_kit_hash(call.mod_component, call.readable, call.readable_user,
                                       call.kit_hash);
}

struct ObserveKitCall {
    const VehicleHandlingNativesState* state = nullptr;
    uint32_t kit_hash = 0u;
    ModKitObservation observation{};
    bool ok = false;
};

void observe_kit_thunk(void* user)
{
    auto& call = *static_cast<ObserveKitCall*>(user);
    const auto& state = *call.state;
    ModKitCatalogView view{};
    if (state.mod_kit_view.catalog != nullptr) {
        view = state.mod_kit_view;
        if (view.readable == nullptr && state.mod_kit_readable != nullptr) {
            view.readable = state.mod_kit_readable;
            view.readable_user = state.mod_kit_readable_user;
        }
    } else if (state.image_base != nullptr) {
        if (!bind_mod_kit_catalog(state.image_base, state.image_size, state.coff_timestamp,
                                  effective_mod_kit_readable(state), state.mod_kit_readable_user,
                                  view)) {
            call.ok = false;
            return;
        }
    } else {
        call.ok = false;
        return;
    }
    call.ok = observe_mod_kit(view, call.kit_hash, call.observation);
}

bool guarded_observe_mod_kit(VehicleHandlingNativesState& state,
                             uint32_t kit_hash,
                             ModKitObservation& out) noexcept
{
    out = {};
    if (kit_hash == 0u)
        return false;
    try {
        ObserveKitCall call{&state, kit_hash, {}, false};
        const FaultReport report = invoke_guarded(observe_kit_thunk, &call);
        if (report.faulted) {
            report_fault(state, "observe_mod_kit", state.image_base, report);
            return false;
        }
        if (!call.ok)
            return false;
        out = std::move(call.observation);
        return true;
    } catch (...) {
        return false;
    }
}

// ---------------------------------------------------------------------------
// Native Handlers
// ---------------------------------------------------------------------------

vise_status_t get_handling_f32_native(void* user, NativeCallContext& ctx) noexcept
{
    ctx.set_return_u64(0u, 0u);
    ctx.set_return_f32(0.0f, 1u);
    auto* const state = static_cast<VehicleHandlingNativesState*>(user);
    if (!ready_for_call(state))
        return VISE_ERR_UNAVAILABLE;

    uint64_t veh_lo = 0u;
    uint64_t veh_hi = 0u;
    if (!valid_handle_args(ctx, veh_lo, veh_hi) || ctx.arg_count < 3u)
        return VISE_OK;

    const uint32_t field_hash = static_cast<uint32_t>(ctx.args[2]);
    const VehicleHandlingFieldDesc* const field = find_vehicle_handling_field(field_hash);
    if (!field)
        return VISE_OK;

    const uintptr_t veh_ptr = resolve_vehicle_ptr(*state, veh_lo, veh_hi);
    if (veh_ptr == 0u)
        return VISE_OK;

    ResolvedHandlingTarget target{};
    if (!resolve_field_target(*state, veh_ptr, *field, target))
        return VISE_OK;

    float value = 0.0f;
    float raw_value = 0.0f;
    uint8_t aux = 0u;
    bool has_aux = false;
    if (!read_resolved_field(*state, *field, target, value, raw_value, aux, has_aux))
        return VISE_OK;

    ctx.set_return_u64(1u, 0u);
    ctx.set_return_f32(value, 1u);
    return VISE_OK;
}

vise_status_t set_handling_f32_native(void* user, NativeCallContext& ctx) noexcept
{
    ctx.set_return_u64(0u);
    auto* const state = static_cast<VehicleHandlingNativesState*>(user);
    if (!ready_for_call(state))
        return VISE_ERR_UNAVAILABLE;

    uint64_t veh_lo = 0u;
    uint64_t veh_hi = 0u;
    if (!valid_handle_args(ctx, veh_lo, veh_hi) || ctx.arg_count < 4u)
        return VISE_OK;

    const uint32_t field_hash = static_cast<uint32_t>(ctx.args[2]);
    const float value = std::bit_cast<float>(static_cast<uint32_t>(ctx.args[3]));
    const VehicleHandlingFieldDesc* const field = find_vehicle_handling_field(field_hash);
    if (!field || !std::isfinite(value) || value < field->min_value || value > field->max_value)
        return VISE_OK;

    const uintptr_t veh_ptr = resolve_vehicle_ptr(*state, veh_lo, veh_hi);
    if (veh_ptr == 0u)
        return VISE_OK;

    ResolvedHandlingTarget target{};
    if (!resolve_field_target(*state, veh_ptr, *field, target))
        return VISE_OK;

    float cur_value = 0.0f;
    float raw_before = 0.0f;
    uint8_t aux_before = 0u;
    bool has_aux = false;
    if (!read_resolved_field(*state, *field, target, cur_value, raw_before, aux_before, has_aux))
        return VISE_OK;

    if (!write_resolved_field(*state, veh_lo, veh_hi, *field, target, value))
        return VISE_OK;

    (void)record_override_baseline(*state, veh_ptr, *field, target, raw_before, aux_before, has_aux);
    ctx.set_return_u64(1u);
    return VISE_OK;
}

vise_status_t reset_handling_field_native(void* user, NativeCallContext& ctx) noexcept
{
    ctx.set_return_u64(0u);
    auto* const state = static_cast<VehicleHandlingNativesState*>(user);
    if (!ready_for_call(state))
        return VISE_ERR_UNAVAILABLE;

    uint64_t veh_lo = 0u;
    uint64_t veh_hi = 0u;
    if (!valid_handle_args(ctx, veh_lo, veh_hi) || ctx.arg_count < 3u)
        return VISE_OK;

    const uint32_t field_hash = static_cast<uint32_t>(ctx.args[2]);
    const VehicleHandlingFieldDesc* const field = find_vehicle_handling_field(field_hash);
    if (!field)
        return VISE_OK;

    const uintptr_t veh_ptr = resolve_vehicle_ptr(*state, veh_lo, veh_hi);
    if (veh_ptr == 0u)
        return VISE_OK;

    VehicleHandlingOverrideEntry saved{};
    bool found = false;
    bool other_uses_aux = false;
    {
        std::lock_guard<std::mutex> guard(state->mutex);
        for (const auto& veh : state->vehicle_overrides) {
            if (veh.vehicle_ptr != veh_ptr)
                continue;
            for (const auto& entry : veh.fields) {
                if (entry.field_hash == field->hash_ci) {
                    saved = entry;
                    found = true;
                    break;
                }
            }
            break;
        }
        if (found && field->kind == VehicleHandlingStorageKind::custom_speed_mult && saved.has_aux) {
            for (const auto& veh : state->vehicle_overrides) {
                for (const auto& entry : veh.fields) {
                    if (veh.vehicle_ptr == veh_ptr && entry.field_hash == field->hash_ci)
                        continue;
                    if (entry.has_aux && entry.aux_addr == saved.aux_addr) {
                        other_uses_aux = true;
                        break;
                    }
                }
                if (other_uses_aux)
                    break;
            }
        }
    }
    if (!found)
        return VISE_OK;

    ResolvedHandlingTarget target{};
    const bool live_ok = resolve_field_target(*state, veh_ptr, *field, target) &&
                         target.target_addr == saved.target_addr &&
                         target.aux_addr == saved.aux_addr;
    if (!live_ok) {
        // Vehicle/component address no longer matches; drop the stale entry without writing.
        std::lock_guard<std::mutex> guard(state->mutex);
        for (auto vit = state->vehicle_overrides.begin(); vit != state->vehicle_overrides.end(); ++vit) {
            if (vit->vehicle_ptr != veh_ptr)
                continue;
            vit->fields.erase(
                std::remove_if(vit->fields.begin(), vit->fields.end(),
                               [&](const VehicleHandlingOverrideEntry& e) {
                                   return e.field_hash == field->hash_ci;
                               }),
                vit->fields.end());
            if (vit->fields.empty())
                state->vehicle_overrides.erase(vit);
            break;
        }
        prune_unused_aux_and_shared_locked(*state);
        return VISE_OK;
    }

    if (!restore_resolved_field(*state, veh_lo, veh_hi, *field, target, saved, !other_uses_aux))
        return VISE_OK;

    {
        std::lock_guard<std::mutex> guard(state->mutex);
        for (auto vit = state->vehicle_overrides.begin(); vit != state->vehicle_overrides.end(); ++vit) {
            if (vit->vehicle_ptr != veh_ptr)
                continue;
            vit->fields.erase(
                std::remove_if(vit->fields.begin(), vit->fields.end(),
                               [&](const VehicleHandlingOverrideEntry& e) {
                                   return e.field_hash == field->hash_ci;
                               }),
                vit->fields.end());
            if (vit->fields.empty())
                state->vehicle_overrides.erase(vit);
            break;
        }
        prune_unused_aux_and_shared_locked(*state);
    }

    ctx.set_return_u64(1u);
    return VISE_OK;
}

vise_status_t reset_handling_native(void* user, NativeCallContext& ctx) noexcept
{
    ctx.set_return_u64(0u);
    auto* const state = static_cast<VehicleHandlingNativesState*>(user);
    if (!ready_for_call(state))
        return VISE_ERR_UNAVAILABLE;

    uint64_t veh_lo = 0u;
    uint64_t veh_hi = 0u;
    if (!valid_handle_args(ctx, veh_lo, veh_hi))
        return VISE_OK;

    const uintptr_t veh_ptr = resolve_vehicle_ptr(*state, veh_lo, veh_hi);
    if (veh_ptr == 0u)
        return VISE_OK;

    std::vector<VehicleHandlingOverrideEntry> snapshot;
    try {
        std::lock_guard<std::mutex> guard(state->mutex);
        for (const auto& veh : state->vehicle_overrides) {
            if (veh.vehicle_ptr == veh_ptr) {
                snapshot = veh.fields;
                break;
            }
        }
    } catch (...) {
        return VISE_ERR_OUT_OF_MEMORY;
    }

    if (snapshot.empty()) {
        ctx.set_return_u64(1u);
        return VISE_OK;
    }

    bool all_ok = true;
    std::vector<uint32_t> cleared_hashes;
    try {
        cleared_hashes.reserve(snapshot.size());
    } catch (...) {
        return VISE_ERR_OUT_OF_MEMORY;
    }

    for (std::size_t i = 0u; i < snapshot.size(); ++i) {
        const auto& entry = snapshot[i];
        const VehicleHandlingFieldDesc* const field = find_vehicle_handling_field(entry.field_hash);
        if (!field) {
            cleared_hashes.push_back(entry.field_hash);
            continue;
        }

        ResolvedHandlingTarget target{};
        const bool live_ok = resolve_field_target(*state, veh_ptr, *field, target) &&
                             target.target_addr == entry.target_addr &&
                             target.aux_addr == entry.aux_addr;
        if (!live_ok) {
            cleared_hashes.push_back(entry.field_hash);
            continue;
        }

        bool restore_aux_bit = true;
        if (field->kind == VehicleHandlingStorageKind::custom_speed_mult && entry.has_aux) {
            for (std::size_t j = i + 1u; j < snapshot.size(); ++j) {
                if (snapshot[j].has_aux && snapshot[j].aux_addr == entry.aux_addr) {
                    restore_aux_bit = false;
                    break;
                }
            }
        }

        if (restore_resolved_field(*state, veh_lo, veh_hi, *field, target, entry, restore_aux_bit)) {
            cleared_hashes.push_back(entry.field_hash);
        } else {
            all_ok = false;
        }
    }

    {
        std::lock_guard<std::mutex> guard(state->mutex);
        for (auto vit = state->vehicle_overrides.begin(); vit != state->vehicle_overrides.end(); ++vit) {
            if (vit->vehicle_ptr != veh_ptr)
                continue;
            vit->fields.erase(
                std::remove_if(vit->fields.begin(), vit->fields.end(),
                               [&](const VehicleHandlingOverrideEntry& e) {
                                   return std::find(cleared_hashes.begin(), cleared_hashes.end(),
                                                    e.field_hash) != cleared_hashes.end();
                               }),
                vit->fields.end());
            if (vit->fields.empty())
                state->vehicle_overrides.erase(vit);
            break;
        }
        prune_unused_aux_and_shared_locked(*state);
    }

    ctx.set_return_u64(all_ok ? 1u : 0u);
    return VISE_OK;
}

vise_status_t get_handling_field_count_native(void* user, NativeCallContext& ctx) noexcept
{
    ctx.set_return_i32(-1);
    auto* const state = static_cast<VehicleHandlingNativesState*>(user);
    if (!ready_for_call(state))
        return VISE_ERR_UNAVAILABLE;
    ctx.set_return_i32(static_cast<int32_t>(kHandlingFields.size()));
    return VISE_OK;
}

vise_status_t get_handling_field_at_native(void* user, NativeCallContext& ctx) noexcept
{
    ctx.set_return_u64(0u);
    auto* const state = static_cast<VehicleHandlingNativesState*>(user);
    if (!ready_for_call(state))
        return VISE_ERR_UNAVAILABLE;
    if (ctx.arg_count < 1u)
        return VISE_OK;
    const int32_t index = static_cast<int32_t>(ctx.args[0]);
    if (index < 0 || static_cast<std::size_t>(index) >= kHandlingFields.size())
        return VISE_OK;
    ctx.set_return_u64(kHandlingFields[static_cast<std::size_t>(index)].hash_ci);
    return VISE_OK;
}

vise_status_t get_handling_field_name_at_native(void* user, NativeCallContext& ctx) noexcept
{
    ctx.set_return_i32(0);
    auto* const state = static_cast<VehicleHandlingNativesState*>(user);
    if (!ready_for_call(state))
        return VISE_ERR_UNAVAILABLE;
    if (ctx.arg_count < 3u)
        return VISE_ERR_INVALID_ARG;

    const int32_t index = static_cast<int32_t>(ctx.args[0]);
    auto* const out = static_cast<char*>(ctx.arg_ptr(1u));
    const int32_t size = static_cast<int32_t>(static_cast<uint32_t>(ctx.arg_u64(2u)));
    if (!out || size < 1)
        return VISE_ERR_INVALID_ARG;

    if (index < 0 || static_cast<std::size_t>(index) >= kHandlingFields.size()) {
        out[0] = '\0';
        ctx.set_return_i32(0);
        return VISE_OK;
    }

    const char* const name = kHandlingFields[static_cast<std::size_t>(index)].name;
    const std::size_t len = std::strlen(name);
    if (len + 1u > static_cast<std::size_t>(size)) {
        out[0] = '\0';
        ctx.set_return_i32(0);
        return VISE_OK;
    }

    std::memcpy(out, name, len + 1u);
    ctx.set_return_i32(static_cast<int32_t>(len));
    return VISE_OK;
}

vise_status_t get_mod_kit_hash_native(void* user, NativeCallContext& ctx) noexcept
{
    ctx.set_return_u64(0u);
    auto* const state = static_cast<VehicleHandlingNativesState*>(user);
    if (!ready_for_call(state))
        return VISE_ERR_UNAVAILABLE;

    uint64_t veh_lo = 0u;
    uint64_t veh_hi = 0u;
    if (!valid_handle_args(ctx, veh_lo, veh_hi))
        return VISE_OK;

    const uintptr_t veh_ptr = resolve_vehicle_ptr(*state, veh_lo, veh_hi);
    if (veh_ptr == 0u)
        return VISE_OK;

    const uintptr_t mod_comp = resolve_vehicle_ecs_component(
        veh_ptr, vehicle_ecs_comp_c1e, state->ecs_components_per_entity_addr,
        state->ecs_index_table_addr, state->ecs_pools_addr, effective_read(*state));
    if (mod_comp < kMinValidPtr)
        return VISE_OK;

    ReadFittedKitCall call{
        reinterpret_cast<const void*>(mod_comp),
        effective_mod_kit_readable(*state),
        state->mod_kit_readable_user,
        0u,
        false,
    };
    const FaultReport report = invoke_guarded(read_fitted_kit_thunk, &call);
    if (report.faulted) {
        report_fault(*state, "read_fitted_mod_kit_hash",
                     reinterpret_cast<const void*>(mod_comp), report);
        return VISE_OK;
    }
    if (!call.ok)
        return VISE_OK;

    ctx.set_return_u64(call.kit_hash);
    return VISE_OK;
}

vise_status_t get_mod_kit_group_count_native(void* user, NativeCallContext& ctx) noexcept
{
    ctx.set_return_i32(-1);
    auto* const state = static_cast<VehicleHandlingNativesState*>(user);
    if (!ready_for_call(state))
        return VISE_ERR_UNAVAILABLE;
    if (ctx.arg_count < 1u)
        return VISE_OK;

    const uint32_t kit_hash = static_cast<uint32_t>(ctx.args[0]);
    ModKitObservation obs{};
    if (!guarded_observe_mod_kit(*state, kit_hash, obs))
        return VISE_OK;

    ctx.set_return_i32(static_cast<int32_t>(obs.groups.size()));
    return VISE_OK;
}

vise_status_t get_mod_kit_item_count_native(void* user, NativeCallContext& ctx) noexcept
{
    ctx.set_return_i32(-1);
    auto* const state = static_cast<VehicleHandlingNativesState*>(user);
    if (!ready_for_call(state))
        return VISE_ERR_UNAVAILABLE;
    if (ctx.arg_count < 2u)
        return VISE_OK;

    const uint32_t kit_hash = static_cast<uint32_t>(ctx.args[0]);
    const int32_t group_index = static_cast<int32_t>(ctx.args[1]);
    if (group_index < 0)
        return VISE_OK;

    ModKitObservation obs{};
    if (!guarded_observe_mod_kit(*state, kit_hash, obs))
        return VISE_OK;
    if (static_cast<std::size_t>(group_index) >= obs.groups.size())
        return VISE_OK;

    ctx.set_return_i32(
        static_cast<int32_t>(obs.groups[static_cast<std::size_t>(group_index)].item_hashes.size()));
    return VISE_OK;
}

vise_status_t get_mod_kit_item_hash_native(void* user, NativeCallContext& ctx) noexcept
{
    ctx.set_return_u64(0u);
    auto* const state = static_cast<VehicleHandlingNativesState*>(user);
    if (!ready_for_call(state))
        return VISE_ERR_UNAVAILABLE;
    if (ctx.arg_count < 3u)
        return VISE_OK;

    const uint32_t kit_hash = static_cast<uint32_t>(ctx.args[0]);
    const int32_t group_index = static_cast<int32_t>(ctx.args[1]);
    const int32_t item_index = static_cast<int32_t>(ctx.args[2]);
    if (group_index < 0 || item_index < 0)
        return VISE_OK;

    ModKitObservation obs{};
    if (!guarded_observe_mod_kit(*state, kit_hash, obs))
        return VISE_OK;
    if (static_cast<std::size_t>(group_index) >= obs.groups.size())
        return VISE_OK;

    const auto& items = obs.groups[static_cast<std::size_t>(group_index)].item_hashes;
    if (static_cast<std::size_t>(item_index) >= items.size())
        return VISE_OK;

    ctx.set_return_u64(items[static_cast<std::size_t>(item_index)]);
    return VISE_OK;
}

} // namespace

void VehicleHandlingNativesState::clear_overrides() noexcept
{
    std::lock_guard<std::mutex> guard(mutex);
    vehicle_overrides.clear();
    shared_handling_stock.clear();
    custom_speed_aux_stock.clear();
    next_seq = 1u;
}

std::span<const VehicleHandlingFieldDesc> vehicle_handling_fields() noexcept
{
    return kHandlingFields;
}

const VehicleHandlingFieldDesc* find_vehicle_handling_field(uint32_t field_hash) noexcept
{
    if (field_hash == 0u)
        return nullptr;
    for (const auto& field : kHandlingFields) {
        if (field.hash_ci == field_hash || field.hash_cs == field_hash)
            return &field;
    }
    return nullptr;
}

bool vehicle_handling_resolve_prologue_matches(const uint8_t* code, std::size_t len) noexcept
{
    static constexpr uint8_t kSig[] = {
        0x56, 0x48, 0x83, 0xEC, 0x20, 0xE8, 0x76, 0x22, 0x70, 0xFF, 0x48, 0x85};
    if (!code || len < sizeof(kSig))
        return false;
    return std::memcmp(code, kSig, sizeof(kSig)) == 0;
}

bool vehicle_ecs_c1e_prologue_matches(const uint8_t* code, std::size_t len) noexcept
{
    static constexpr uint8_t kSig[] = {
        0x89, 0xC8, 0x25, 0x00, 0x00, 0x3E, 0x00, 0x3D,
        0x00, 0x00, 0x04, 0x00, 0x75, 0x3A, 0x81, 0xE1};
    if (!code || len < sizeof(kSig))
        return false;
    return std::memcmp(code, kSig, sizeof(kSig)) == 0;
}

bool vehicle_wheel_height_prologues_match(const uint8_t* get_wheel_code,
                                          std::size_t get_wheel_len,
                                          const uint8_t* set_height_code,
                                          std::size_t set_height_len,
                                          const uint8_t* set_visual_code,
                                          std::size_t set_visual_len) noexcept
{
    static constexpr uint8_t kSigWheel[] = {
        0x41, 0x89, 0xD0, 0x41, 0x8D, 0x40, 0xE2, 0x83, 0xF8, 0x15, 0x77, 0x21};
    static constexpr uint8_t kSigHeight[] = {
        0xC5, 0xFA, 0x11, 0x49, 0x48, 0xE9, 0xE6, 0xFC, 0xD1, 0x02};
    static constexpr uint8_t kSigVisual[] = {
        0x56, 0x48, 0x83, 0xEC, 0x40, 0xC5, 0xF8, 0x29,
        0x7C, 0x24, 0x30, 0xC5, 0xF8, 0x29, 0x74, 0x24};
    if (!get_wheel_code || get_wheel_len < sizeof(kSigWheel) ||
        !set_height_code || set_height_len < sizeof(kSigHeight) ||
        !set_visual_code || set_visual_len < sizeof(kSigVisual)) {
        return false;
    }
    return std::memcmp(get_wheel_code, kSigWheel, sizeof(kSigWheel)) == 0 &&
           std::memcmp(set_height_code, kSigHeight, sizeof(kSigHeight)) == 0 &&
           std::memcmp(set_visual_code, kSigVisual, sizeof(kSigVisual)) == 0;
}

uintptr_t resolve_vehicle_ecs_component(uintptr_t vehicle_ptr,
                                        uint8_t component_id,
                                        uintptr_t components_per_entity_addr,
                                        uintptr_t index_table_addr,
                                        uintptr_t pools_addr,
                                        VehicleHandlingMemoryReadFn read_fn) noexcept
{
    if (!read_fn || vehicle_ptr < kMinValidPtr ||
        components_per_entity_addr < kMinValidPtr ||
        index_table_addr < kMinValidPtr ||
        pools_addr < kMinValidPtr) {
        return 0u;
    }

    uint8_t entity_type = 0u;
    uint32_t ecs_handle = 0u;
    if (!read_val(read_fn, vehicle_ptr + vehicle_entity_type_offset, entity_type) ||
        entity_type != vehicle_entity_type_expected ||
        !read_val(read_fn, vehicle_ptr + vehicle_ecs_handle_offset, ecs_handle)) {
        return 0u;
    }
    if ((ecs_handle & vehicle_ecs_domain_mask) != vehicle_ecs_domain_tag)
        return 0u;

    const uint32_t slot = ecs_handle & vehicle_ecs_slot_mask;
    uint32_t comps_per_entity = 0u;
    uintptr_t index_table = 0u;
    uintptr_t pools = 0u;
    if (!read_val(read_fn, components_per_entity_addr, comps_per_entity) ||
        comps_per_entity <= component_id || comps_per_entity > kMaxComponentsPerEntity ||
        !read_val(read_fn, index_table_addr, index_table) || index_table < kMinValidPtr ||
        !read_val(read_fn, pools_addr, pools) || pools < kMinValidPtr) {
        return 0u;
    }

    const uint64_t flat_idx =
        static_cast<uint64_t>(slot) * static_cast<uint64_t>(comps_per_entity) +
        static_cast<uint64_t>(component_id);
    if (flat_idx > (std::numeric_limits<uintptr_t>::max() - index_table) / sizeof(uint16_t))
        return 0u;

    uint16_t dense_idx = vehicle_ecs_absent_index;
    if (!read_val(read_fn, index_table + static_cast<uintptr_t>(flat_idx) * sizeof(uint16_t),
                  dense_idx) ||
        dense_idx == vehicle_ecs_absent_index) {
        return 0u;
    }

    const uintptr_t span_addr = pools + static_cast<uintptr_t>(component_id) * kComponentPoolSpanSize;
    uintptr_t pool_base = 0u;
    uint64_t elem_stride = 0u;
    if (!read_val(read_fn, span_addr, pool_base) || pool_base < kMinValidPtr ||
        !read_val(read_fn, span_addr + sizeof(uintptr_t), elem_stride) ||
        elem_stride == 0u || elem_stride > kMaxComponentStride) {
        return 0u;
    }

    const uint64_t byte_offset = static_cast<uint64_t>(dense_idx) * elem_stride;
    if (byte_offset > std::numeric_limits<uintptr_t>::max() - pool_base)
        return 0u;
    return pool_base + static_cast<uintptr_t>(byte_offset);
}

bool default_vehicle_handling_read(uintptr_t addr, void* dst, std::size_t size) noexcept
{
    if (!dst || size == 0u || addr < kMinValidPtr)
        return false;
#ifdef _WIN32
    constexpr DWORD kReadMask = PAGE_READONLY | PAGE_READWRITE | PAGE_WRITECOPY |
                                PAGE_EXECUTE_READ | PAGE_EXECUTE_READWRITE |
                                PAGE_EXECUTE_WRITECOPY;
    if (!range_has_protection(addr, size, kReadMask))
        return false;
#elif defined(PENGVIN_NATIVE)
    if (!pengvin_vise_memory_readable(addr, size))
        return false;
#endif
    GuardedMemcpyArgs args{dst, reinterpret_cast<const void*>(addr), size};
    return !invoke_guarded(guarded_memcpy_thunk, &args).faulted;
}

bool default_vehicle_handling_write(uintptr_t addr, const void* src, std::size_t size) noexcept
{
    if (!src || size == 0u || addr < kMinValidPtr)
        return false;
#ifdef _WIN32
    constexpr DWORD kWriteMask =
        PAGE_READWRITE | PAGE_WRITECOPY | PAGE_EXECUTE_READWRITE | PAGE_EXECUTE_WRITECOPY;
    if (!range_has_protection(addr, size, kWriteMask))
        return false;
#elif defined(PENGVIN_NATIVE)
    if (!pengvin_vise_memory_writable(addr, size))
        return false;
#endif
    GuardedMemcpyArgs args{reinterpret_cast<void*>(addr), src, size};
    return !invoke_guarded(guarded_memcpy_thunk, &args).faulted;
}

bool default_vehicle_handling_readable(const void* bytes, std::size_t size, void*) noexcept
{
    if (!bytes || size == 0u)
        return false;
    const auto addr = reinterpret_cast<uintptr_t>(bytes);
    if (addr < kMinValidPtr)
        return false;
#ifdef _WIN32
    constexpr DWORD kReadMask = PAGE_READONLY | PAGE_READWRITE | PAGE_WRITECOPY |
                                PAGE_EXECUTE_READ | PAGE_EXECUTE_READWRITE |
                                PAGE_EXECUTE_WRITECOPY;
    return range_has_protection(addr, size, kReadMask);
#elif defined(PENGVIN_NATIVE)
    return pengvin_vise_memory_readable(addr, size);
#else
    return true;
#endif
}

vise_status_t register_vehicle_handling_natives(NativeRegistry& registry,
                                                VehicleHandlingNativesState& state)
{
    struct Entry {
        uint64_t hash;
        NativeHandler fn;
        const char* name;
    };
    const std::array<Entry, 11> entries{{
        {get_vehicle_handling_f32_hash, &get_handling_f32_native, get_vehicle_handling_f32_name},
        {set_vehicle_handling_f32_hash, &set_handling_f32_native, set_vehicle_handling_f32_name},
        {reset_vehicle_handling_field_hash, &reset_handling_field_native,
         reset_vehicle_handling_field_name},
        {reset_vehicle_handling_hash, &reset_handling_native, reset_vehicle_handling_name},
        {get_vehicle_handling_field_count_hash, &get_handling_field_count_native,
         get_vehicle_handling_field_count_name},
        {get_vehicle_handling_field_at_hash, &get_handling_field_at_native,
         get_vehicle_handling_field_at_name},
        {get_vehicle_handling_field_name_at_hash, &get_handling_field_name_at_native,
         get_vehicle_handling_field_name_at_name},
        {get_vehicle_mod_kit_hash_hash, &get_mod_kit_hash_native, get_vehicle_mod_kit_hash_name},
        {get_vehicle_mod_kit_group_count_hash, &get_mod_kit_group_count_native,
         get_vehicle_mod_kit_group_count_name},
        {get_vehicle_mod_kit_item_count_hash, &get_mod_kit_item_count_native,
         get_vehicle_mod_kit_item_count_name},
        {get_vehicle_mod_kit_item_hash_hash, &get_mod_kit_item_hash_native,
         get_vehicle_mod_kit_item_hash_name},
    }};
    for (const auto& entry : entries) {
        const vise_status_t st = registry.register_native(entry.hash, entry.fn, &state, entry.name);
        if (st != VISE_OK)
            return st;
    }
    return VISE_OK;
}

} // namespace vise::core
