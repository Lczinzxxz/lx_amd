#include <vise/law_natives.hpp>

#include <array>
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

constexpr uintptr_t kMinValidPtr = 0x10000u;
#ifdef _WIN32
constexpr uintptr_t kMaxUserAddr = 0x00007FFFFFFEFFFFull;
#endif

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
    if (addr < kMinValidPtr || addr > kMaxUserAddr || size == 0u ||
        addr > (std::numeric_limits<uintptr_t>::max)() - size ||
        (addr + size) > (kMaxUserAddr + 1u)) {
        return false;
    }
    uintptr_t cursor = addr;
    const uintptr_t end = addr + size;
    while (cursor < end) {
        MEMORY_BASIC_INFORMATION mbi{};
        if (!::VirtualQuery(reinterpret_cast<const void*>(cursor), &mbi, sizeof(mbi)))
            return false;
        if (mbi.State != MEM_COMMIT ||
            (mbi.Protect & (PAGE_GUARD | PAGE_NOACCESS)) != 0u ||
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

LawMemoryReadFn effective_read(const LawNativesState& state) noexcept
{
    return state.read_bytes ? state.read_bytes : &default_law_read;
}

LawMemoryWriteFn effective_write(const LawNativesState& state) noexcept
{
    return state.write_bytes ? state.write_bytes : &default_law_write;
}

template <typename T>
bool read_val(LawMemoryReadFn fn, uintptr_t addr, T& out) noexcept
{
    return fn && fn(addr, &out, sizeof(T));
}

template <typename T>
bool write_val(LawMemoryWriteFn fn, uintptr_t addr, const T& val) noexcept
{
    return fn && fn(addr, &val, sizeof(T));
}

bool ready_for_call(const LawNativesState* state) noexcept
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

void report_fault(LawNativesState& state,
                  const char* stage,
                  const void* target,
                  const FaultReport& report) noexcept
{
    state.disabled.store(true, std::memory_order_release);
    if (state.on_fault)
        state.on_fault(stage, target, report);
}

struct ResolvePedCall {
    uintptr_t (VISE_GAME_CALL *fn)(const uint64_t*) = nullptr;
    const uint64_t* handle = nullptr;
    uintptr_t result = 0u;
};

void resolve_ped_thunk(void* user)
{
    auto& call = *static_cast<ResolvePedCall*>(user);
    call.result = call.fn(call.handle);
}

struct GetC4ACall {
    uintptr_t (VISE_GAME_CALL *fn)(uint32_t) = nullptr;
    uint32_t ecs_handle = 0u;
    uintptr_t result = 0u;
};

void get_c4a_thunk(void* user)
{
    auto& call = *static_cast<GetC4ACall*>(user);
    call.result = call.fn(call.ecs_handle);
}

struct ResolveIncidentCall {
    uintptr_t (VISE_GAME_CALL *fn)(uint32_t, bool) = nullptr;
    uint32_t handle = 0u;
    bool include_inactive = false;
    uintptr_t result = 0u;
};

void resolve_incident_thunk(void* user)
{
    auto& call = *static_cast<ResolveIncidentCall*>(user);
    call.result = call.fn(call.handle, call.include_inactive);
}

uintptr_t resolve_ped_c4a(LawNativesState& state, uint64_t ped_lo, uint64_t ped_hi) noexcept
{
    if (!state.game.resolve_ped || !state.game.get_c4a)
        return 0u;

    alignas(16) const uint64_t handle[2]{ped_lo, ped_hi};
    ResolvePedCall ped_call{state.game.resolve_ped, handle, 0u};
    const FaultReport ped_fault = invoke_guarded(resolve_ped_thunk, &ped_call);
    if (ped_fault.faulted) {
        report_fault(state, "resolve_ped", reinterpret_cast<const void*>(state.game.resolve_ped),
                     ped_fault);
        return 0u;
    }
    if (ped_call.result < kMinValidPtr)
        return 0u;

    uint32_t ecs_handle = 0u;
    if (!read_val(effective_read(state), ped_call.result + law_ped_ecs_handle_offset, ecs_handle) ||
        ecs_handle == 0u) {
        return 0u;
    }

    GetC4ACall c4a_call{state.game.get_c4a, ecs_handle, 0u};
    const FaultReport c4a_fault = invoke_guarded(get_c4a_thunk, &c4a_call);
    if (c4a_fault.faulted) {
        report_fault(state, "get_c4a", reinterpret_cast<const void*>(state.game.get_c4a),
                     c4a_fault);
        return 0u;
    }
    return c4a_call.result >= kMinValidPtr ? c4a_call.result : 0u;
}

uintptr_t resolve_incident_ptr(LawNativesState& state, uint32_t incident_handle) noexcept
{
    if (!state.game.resolve_incident)
        return 0u;
    ResolveIncidentCall call{state.game.resolve_incident, incident_handle, false, 0u};
    const FaultReport report = invoke_guarded(resolve_incident_thunk, &call);
    if (report.faulted) {
        report_fault(state, "resolve_incident",
                     reinterpret_cast<const void*>(state.game.resolve_incident), report);
        return 0u;
    }
    return call.result >= kMinValidPtr ? call.result : 0u;
}

// VISE::_LAW_GET_PED_STATE (h->b,i32,i32,i32)
vise_status_t law_get_ped_state_native(void* user, NativeCallContext& ctx) noexcept
{
    ctx.set_return_u64(0u, 0u);
    ctx.set_return_i32(0, 1u);
    ctx.set_return_i32(0, 2u);
    ctx.set_return_i32(0, 3u);

    auto* const state = static_cast<LawNativesState*>(user);
    if (!ready_for_call(state))
        return VISE_ERR_UNAVAILABLE;

    uint64_t ped_lo = 0u;
    uint64_t ped_hi = 0u;
    if (!valid_handle_args(ctx, ped_lo, ped_hi))
        return VISE_OK;

    const uintptr_t c4a = resolve_ped_c4a(*state, ped_lo, ped_hi);
    if (c4a == 0u)
        return VISE_OK;

    const auto reader = effective_read(*state);
    int32_t wanted_level = 0;
    int32_t wanted_score = 0;
    uint8_t num_pursuers = 0u;
    if (!read_val(reader, c4a + law_c4a_wanted_level_offset, wanted_level) ||
        !read_val(reader, c4a + law_c4a_wanted_score_offset, wanted_score) ||
        !read_val(reader, c4a + law_c4a_num_pursuers_offset, num_pursuers)) {
        return VISE_OK;
    }

    ctx.set_return_u64(1u, 0u);
    ctx.set_return_i32(wanted_level, 1u);
    ctx.set_return_i32(wanted_score, 2u);
    ctx.set_return_i32(static_cast<int32_t>(num_pursuers), 3u);
    return VISE_OK;
}

// VISE::_LAW_GET_PED_FLAGS (h->b,u32)
vise_status_t law_get_ped_flags_native(void* user, NativeCallContext& ctx) noexcept
{
    ctx.set_return_u64(0u, 0u);
    ctx.set_return_u64(0u, 1u);

    auto* const state = static_cast<LawNativesState*>(user);
    if (!ready_for_call(state))
        return VISE_ERR_UNAVAILABLE;

    uint64_t ped_lo = 0u;
    uint64_t ped_hi = 0u;
    if (!valid_handle_args(ctx, ped_lo, ped_hi))
        return VISE_OK;

    const uintptr_t c4a = resolve_ped_c4a(*state, ped_lo, ped_hi);
    if (c4a == 0u)
        return VISE_OK;

    uint32_t flags = 0u;
    if (!read_val(effective_read(*state), c4a + law_c4a_flags_offset, flags))
        return VISE_OK;

    ctx.set_return_u64(1u, 0u);
    ctx.set_return_u64(static_cast<uint64_t>(flags), 1u);
    return VISE_OK;
}

// VISE::_LAW_SET_PED_FLAG (h,i32,b->b)
vise_status_t law_set_ped_flag_native(void* user, NativeCallContext& ctx) noexcept
{
    ctx.set_return_u64(0u);

    auto* const state = static_cast<LawNativesState*>(user);
    if (!ready_for_call(state))
        return VISE_ERR_UNAVAILABLE;

    uint64_t ped_lo = 0u;
    uint64_t ped_hi = 0u;
    if (!valid_handle_args(ctx, ped_lo, ped_hi) || ctx.arg_count < 4u)
        return VISE_OK;

    const int32_t bit_index = ctx.arg_i32(2);
    if (!law_flag_bit_is_verified(bit_index))
        return VISE_OK;
    const bool enable = ctx.arg_u64(3) != 0u;

    const uintptr_t c4a = resolve_ped_c4a(*state, ped_lo, ped_hi);
    if (c4a == 0u)
        return VISE_OK;

    const uintptr_t flags_addr = c4a + law_c4a_flags_offset;
    uint32_t flags = 0u;
    if (!read_val(effective_read(*state), flags_addr, flags))
        return VISE_OK;

    const uint32_t bit_mask = 1u << static_cast<uint32_t>(bit_index);
    const uint32_t updated = enable ? (flags | bit_mask) : (flags & ~bit_mask);
    if (!write_val(effective_write(*state), flags_addr, updated))
        return VISE_OK;

    ctx.set_return_u64(1u);
    return VISE_OK;
}

// VISE::_LAW_GET_MAX_WANTED (->i32)
vise_status_t law_get_max_wanted_native(void* user, NativeCallContext& ctx) noexcept
{
    ctx.set_return_i32(-1);

    auto* const state = static_cast<LawNativesState*>(user);
    if (!ready_for_call(state))
        return VISE_ERR_UNAVAILABLE;

    if (state->game.max_wanted_level_addr < kMinValidPtr)
        return VISE_OK;

    int32_t max_wanted = -1;
    if (!read_val(effective_read(*state), state->game.max_wanted_level_addr, max_wanted))
        return VISE_OK;

    if (max_wanted < 0 || max_wanted > law_max_wanted_level_cap)
        return VISE_OK;

    ctx.set_return_i32(max_wanted);
    return VISE_OK;
}

// VISE::_LAW_GET_THREAT_STATE (h->i32)
vise_status_t law_get_threat_state_native(void* user, NativeCallContext& ctx) noexcept
{
    ctx.set_return_i32(-1);

    auto* const state = static_cast<LawNativesState*>(user);
    if (!ready_for_call(state))
        return VISE_ERR_UNAVAILABLE;

    uint64_t ped_lo = 0u;
    uint64_t ped_hi = 0u;
    if (!valid_handle_args(ctx, ped_lo, ped_hi))
        return VISE_OK;

    const uintptr_t c4a = resolve_ped_c4a(*state, ped_lo, ped_hi);
    if (c4a == 0u)
        return VISE_OK;

    int32_t threat_state = -1;
    if (!read_val(effective_read(*state), c4a + law_c4a_threat_state_offset, threat_state))
        return VISE_OK;

    ctx.set_return_i32(threat_state);
    return VISE_OK;
}

// VISE::_LAW_GET_PED_INCIDENT_ID (h->i32)
vise_status_t law_get_ped_incident_id_native(void* user, NativeCallContext& ctx) noexcept
{
    ctx.set_return_i32(0);

    auto* const state = static_cast<LawNativesState*>(user);
    if (!ready_for_call(state))
        return VISE_ERR_UNAVAILABLE;

    if (!state->game.resolve_incident)
        return VISE_OK;

    uint64_t ped_lo = 0u;
    uint64_t ped_hi = 0u;
    if (!valid_handle_args(ctx, ped_lo, ped_hi))
        return VISE_OK;

    const uintptr_t c4a = resolve_ped_c4a(*state, ped_lo, ped_hi);
    if (c4a == 0u)
        return VISE_OK;

    const auto reader = effective_read(*state);
    constexpr std::array<std::size_t, law_c4a_incident_slot_count> kSlotOffsets = {
        law_c4a_incident_slot0_offset,
        law_c4a_incident_slot1_offset,
        law_c4a_incident_slot2_offset,
    };

    for (const std::size_t slot_offset : kSlotOffsets) {
        if (state->disabled.load(std::memory_order_acquire))
            break;

        uint32_t incident_handle = 0u;
        if (!read_val(reader, c4a + slot_offset, incident_handle))
            continue;
        if (incident_handle == 0u || incident_handle == law_invalid_incident_handle)
            continue;

        const uintptr_t incident = resolve_incident_ptr(*state, incident_handle);
        if (state->disabled.load(std::memory_order_acquire))
            break;
        if (incident < kMinValidPtr)
            continue;

        int32_t incident_type = 0;
        if (!read_val(reader, incident + law_incident_type_offset, incident_type) ||
            incident_type != law_incident_type_law) {
            continue;
        }

        int32_t incident_id = 0;
        if (!read_val(reader, incident + law_incident_id_offset, incident_id) ||
            incident_id == 0) {
            continue;
        }

        ctx.set_return_i32(incident_id);
        return VISE_OK;
    }

    return VISE_OK;
}

} // namespace

bool resolve_law_natives(uint64_t image_base,
                         uint32_t image_size,
                         LawNativesGame& out) noexcept
{
    out = {};
    if (image_base < kMinValidPtr || image_size < law_min_image_size)
        return false;
    if (image_base > (std::numeric_limits<uintptr_t>::max)() - static_cast<uint64_t>(image_size))
        return false;

    const auto rva_fits = [image_size](uintptr_t rva, std::size_t bytes) noexcept -> bool {
        return bytes <= static_cast<std::size_t>(image_size) &&
               rva <= static_cast<uintptr_t>(image_size) - bytes;
    };
    if (!rva_fits(law_resolve_ped_rva, 1u) ||
        !rva_fits(law_cped_ecs_c4a_getter_rva, 1u) ||
        !rva_fits(law_resolve_incident_handle_rva, 1u) ||
        !rva_fits(law_max_wanted_level_rva, sizeof(int32_t)) ||
        !rva_fits(law_incident_pool_rva, sizeof(uintptr_t))) {
        return false;
    }

    const auto base = static_cast<uintptr_t>(image_base);
    out.image_base = image_base;
    out.image_size = image_size;
    out.max_wanted_level_addr = base + law_max_wanted_level_rva;
    out.incident_pool_addr = base + law_incident_pool_rva;
    out.resolve_ped =
        reinterpret_cast<uintptr_t (VISE_GAME_CALL *)(const uint64_t*)>(base + law_resolve_ped_rva);
    out.get_c4a =
        reinterpret_cast<uintptr_t (VISE_GAME_CALL *)(uint32_t)>(base + law_cped_ecs_c4a_getter_rva);
    out.resolve_incident =
        reinterpret_cast<uintptr_t (VISE_GAME_CALL *)(uint32_t, bool)>(base + law_resolve_incident_handle_rva);
    return true;
}

bool default_law_read(uintptr_t addr, void* dst, std::size_t size) noexcept
{
    if (!dst || size == 0u || addr < kMinValidPtr ||
        addr > (std::numeric_limits<uintptr_t>::max)() - size) {
        return false;
    }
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

bool default_law_write(uintptr_t addr, const void* src, std::size_t size) noexcept
{
    if (!src || size == 0u || addr < kMinValidPtr ||
        addr > (std::numeric_limits<uintptr_t>::max)() - size) {
        return false;
    }
#ifdef _WIN32
    constexpr DWORD kWriteMask =
        PAGE_READWRITE | PAGE_WRITECOPY | PAGE_EXECUTE_READWRITE | PAGE_EXECUTE_WRITECOPY;
    if (!range_has_protection(addr, size, kWriteMask))
        return false;
#endif
    GuardedMemcpyArgs args{reinterpret_cast<void*>(addr), src, size};
    return !invoke_guarded(guarded_memcpy_thunk, &args).faulted;
}

vise_status_t register_law_natives(NativeRegistry& registry, LawNativesState& state)
{
    struct Entry {
        uint64_t hash;
        NativeHandler fn;
        const char* name;
    };
    const std::array<Entry, 6> entries{{
        {law_get_ped_state_hash, &law_get_ped_state_native, law_get_ped_state_name},
        {law_get_ped_flags_hash, &law_get_ped_flags_native, law_get_ped_flags_name},
        {law_set_ped_flag_hash, &law_set_ped_flag_native, law_set_ped_flag_name},
        {law_get_max_wanted_hash, &law_get_max_wanted_native, law_get_max_wanted_name},
        {law_get_threat_state_hash, &law_get_threat_state_native, law_get_threat_state_name},
        {law_get_ped_incident_id_hash, &law_get_ped_incident_id_native,
         law_get_ped_incident_id_name},
    }};
    for (const auto& entry : entries) {
        if (registry.contains(entry.hash))
            return VISE_ERR_ALREADY_REGISTERED;
    }
    for (const auto& entry : entries) {
        const vise_status_t st = registry.register_native(entry.hash, entry.fn, &state, entry.name);
        if (st != VISE_OK)
            return st;
    }
    return VISE_OK;
}

} // namespace vise::core
