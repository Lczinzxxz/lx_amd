#include <vise/door_natives.hpp>

#include <algorithm>
#include <array>
#include <bit>
#include <cmath>
#include <cstring>
#include <limits>
#include <utility>
#include <vector>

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
constexpr uint32_t kMinEntityStride = 0x80u;
constexpr uint32_t kMaxEntityStride = 0x4000u;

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

struct CustomReadCall {
    EntityPoolMemoryReadFn fn = nullptr;
    uintptr_t addr = 0u;
    void* dst = nullptr;
    std::size_t size = 0u;
    bool ok = false;
};

void custom_read_thunk(void* user)
{
    auto& call = *static_cast<CustomReadCall*>(user);
    call.ok = call.fn(call.addr, call.dst, call.size);
}

#ifdef _WIN32
bool query_readable_span(uintptr_t addr,
                         std::size_t size,
                         uintptr_t& out_region_base,
                         uintptr_t& out_region_end) noexcept
{
    out_region_base = 0u;
    out_region_end = 0u;
    if (addr < kMinValidPtr || addr > kMaxUserAddr || size == 0u ||
        addr > (std::numeric_limits<uintptr_t>::max)() - size ||
        (addr + size) > (kMaxUserAddr + 1u)) {
        return false;
    }
    constexpr DWORD kReadMask = PAGE_READONLY | PAGE_READWRITE | PAGE_WRITECOPY |
                                PAGE_EXECUTE_READ | PAGE_EXECUTE_READWRITE |
                                PAGE_EXECUTE_WRITECOPY;
    uintptr_t cursor = addr;
    const uintptr_t end = addr + size;
    uintptr_t first_base = 0u;
    uintptr_t last_end = 0u;
    bool first = true;
    while (cursor < end) {
        MEMORY_BASIC_INFORMATION mbi{};
        if (!::VirtualQuery(reinterpret_cast<const void*>(cursor), &mbi, sizeof(mbi)))
            return false;
        if (mbi.State != MEM_COMMIT ||
            (mbi.Protect & (PAGE_GUARD | PAGE_NOACCESS)) != 0u ||
            (mbi.Protect & kReadMask) == 0u) {
            return false;
        }
        const uintptr_t region_base = reinterpret_cast<uintptr_t>(mbi.BaseAddress);
        const uintptr_t region_end = region_base + mbi.RegionSize;
        if (region_end <= cursor)
            return false;
        if (first) {
            first_base = region_base;
            first = false;
        }
        last_end = region_end;
        cursor = region_end;
    }
    out_region_base = first_base;
    out_region_end = last_end;
    return true;
}
#endif

// Per-walk local readable region cache (only used for default process reads;
// custom state.read_bytes hooks are always invoked directly under invoke_guarded).
struct DoorWalkReader {
    EntityPoolMemoryReadFn custom = nullptr;
    std::atomic<bool>* disabled = nullptr;
    void (*on_fault)(const char* stage, const void* target,
                     const FaultReport& report) noexcept = nullptr;
#ifdef _WIN32
    std::array<std::pair<uintptr_t, uintptr_t>, 4> regions{};
    std::size_t cursor = 0u;
#endif

    bool read_bytes(uintptr_t addr, void* dst, std::size_t size) noexcept
    {
        if (!dst || size == 0u || addr < kMinValidPtr ||
            addr > (std::numeric_limits<uintptr_t>::max)() - size) {
            return false;
        }
        if (disabled && disabled->load(std::memory_order_acquire))
            return false;

        if (custom) {
            CustomReadCall call{custom, addr, dst, size, false};
            const FaultReport report = invoke_guarded(custom_read_thunk, &call);
            if (report.faulted) {
                if (disabled)
                    disabled->store(true, std::memory_order_release);
                if (on_fault)
                    on_fault("read_bytes", reinterpret_cast<const void*>(custom), report);
                return false;
            }
            return call.ok;
        }

#ifdef _WIN32
        const uintptr_t end = addr + size;
        bool cached = false;
        for (const auto& [base, region_end] : regions) {
            if (addr >= base && end <= region_end) {
                cached = true;
                break;
            }
        }
        if (!cached) {
            uintptr_t rbase = 0u;
            uintptr_t rend = 0u;
            if (!query_readable_span(addr, size, rbase, rend))
                return false;
            regions[cursor] = {rbase, rend};
            cursor = (cursor + 1u) % regions.size();
        }
#endif
        GuardedMemcpyArgs args{dst, reinterpret_cast<const void*>(addr), size};
        if (invoke_guarded(guarded_memcpy_thunk, &args).faulted) {
#ifdef _WIN32
            regions.fill({0u, 0u});
#endif
            return false;
        }
        return true;
    }

    template <typename T>
    bool read(uintptr_t addr, T& out) noexcept
    {
        return read_bytes(addr, &out, sizeof(T));
    }
};

bool ready_for_call(const DoorNativesState* state) noexcept
{
    if (!state || state->disabled.load(std::memory_order_acquire))
        return false;
    if (state->thread_ready && !state->thread_ready())
        return false;
    return true;
}

bool addr_in_image(uintptr_t addr, std::size_t bytes, uint64_t image_base,
                   uint32_t image_size) noexcept
{
    if (image_base == 0u || image_size == 0u)
        return true;
    if (addr < image_base || bytes > static_cast<std::size_t>(image_size))
        return false;
    return (addr - static_cast<uintptr_t>(image_base)) <=
           static_cast<uintptr_t>(image_size) - bytes;
}

bool read_table_header_with_reader(const DoorNativesState& state,
                                   DoorWalkReader& reader,
                                   RawDoorTableHeader& out) noexcept
{
    out = {};
    if (state.game.door_table_addr < kMinValidPtr)
        return false;

    RawDoorTableHeader header{};
    if (!reader.read(state.game.door_table_addr, header))
        return false;

    if (header.group_count == 0u || header.group_count > door_table_max_groups ||
        (header.group_count & (header.group_count - 1u)) != 0u ||
        header.groups < kMinValidPtr) {
        return false;
    }

    const uint64_t slot_capacity =
        static_cast<uint64_t>(header.group_count) * static_cast<uint64_t>(door_table_group_slots);
    if (static_cast<uint64_t>(header.door_count) > slot_capacity)
        return false;

    const uint64_t table_bytes =
        static_cast<uint64_t>(header.group_count) * static_cast<uint64_t>(sizeof(RawDoorTableGroup));
    if (table_bytes > (std::numeric_limits<uintptr_t>::max)() - header.groups)
        return false;

    out = header;
    return true;
}

bool read_object_pool_header(const DoorNativesState& state,
                             DoorWalkReader& reader,
                             RawEntityPoolHeader& out) noexcept
{
    out = {};
    if (state.game.object_pool_ptr_addr < kMinValidPtr)
        return false;

    uintptr_t pool_ptr = 0u;
    if (!reader.read(state.game.object_pool_ptr_addr, pool_ptr) || pool_ptr < kMinValidPtr)
        return false;

    RawEntityPoolHeader header{};
    if (!reader.read(pool_ptr, header))
        return false;

    if (header.storage < kMinValidPtr || header.slots < kMinValidPtr ||
        header.stride < kMinEntityStride || header.stride > kMaxEntityStride ||
        header.capacity == 0u || header.capacity > entity_pool_max_object_capacity ||
        header.mask == 0u) {
        return false;
    }

    const uint64_t storage_span =
        static_cast<uint64_t>(header.capacity) * static_cast<uint64_t>(header.stride);
    const uint64_t slots_span =
        static_cast<uint64_t>(header.capacity) * static_cast<uint64_t>(sizeof(uint32_t));
    if (storage_span > (std::numeric_limits<uintptr_t>::max)() - header.storage ||
        slots_span > (std::numeric_limits<uintptr_t>::max)() - header.slots) {
        return false;
    }

    out = header;
    return true;
}

bool read_valid_door_record(const DoorNativesState& state,
                            uint64_t expected_id,
                            uintptr_t record_ptr,
                            DoorWalkReader& reader,
                            std::array<uint8_t, door_record_probe_bytes>& out_bytes) noexcept
{
    if (expected_id == 0u || record_ptr < kMinValidPtr)
        return false;
    if (!reader.read_bytes(record_ptr, out_bytes.data(), out_bytes.size()))
        return false;

    uintptr_t vtable = 0u;
    uint64_t record_id = 0u;
    std::memcpy(&vtable, out_bytes.data() + door_record_vtable_offset, sizeof(vtable));
    std::memcpy(&record_id, out_bytes.data() + door_record_id_offset, sizeof(record_id));

    if (record_id != expected_id || vtable < kMinValidPtr)
        return false;
    if (!addr_in_image(vtable, sizeof(uintptr_t), state.game.image_base, state.game.image_size))
        return false;
    return true;
}

bool resolve_door_object_pos(const DoorNativesState& state,
                             const RawEntityPoolHeader& obj_pool,
                             uint32_t obj_handle,
                             DoorWalkReader& reader,
                             EntityPoolVec3& out_pos) noexcept
{
    out_pos = {};
    if (obj_handle == door_unstreamed_object_handle)
        return false;

    const uint32_t idx = obj_handle & entity_pool_index_mask;
    if (idx >= obj_pool.capacity)
        return false;

    const uintptr_t slot_addr =
        obj_pool.slots + static_cast<uintptr_t>(idx) * sizeof(uint32_t);
    uint32_t slot_state = 0u;
    if (!reader.read(slot_addr, slot_state))
        return false;
    if (!pool_handle_matches_slot(obj_handle, obj_pool.capacity, slot_state, obj_pool.mask))
        return false;

    const uintptr_t entity_addr =
        obj_pool.storage + static_cast<uintptr_t>(idx) * obj_pool.stride;
    std::array<uint8_t, entity_header_probe_bytes> entity_bytes{};
    if (!reader.read_bytes(entity_addr, entity_bytes.data(), entity_bytes.size()))
        return false;

    uintptr_t vtable = 0u;
    uintptr_t archetype = 0u;
    std::memcpy(&vtable, entity_bytes.data() + entity_vtable_offset, sizeof(vtable));
    std::memcpy(&archetype, entity_bytes.data() + entity_archetype_offset, sizeof(archetype));
    const uint8_t ent_type = entity_bytes[entity_type_offset];

    if (ent_type != entity_type_object || vtable < kMinValidPtr || archetype < kMinValidPtr)
        return false;
    if (!addr_in_image(vtable, 2u * sizeof(uintptr_t), state.game.image_base,
                       state.game.image_size)) {
        return false;
    }

    uintptr_t exists_method = 0u;
    if (!reader.read(vtable + sizeof(uintptr_t), exists_method) || exists_method < kMinValidPtr)
        return false;
    if (!addr_in_image(exists_method, 1u, state.game.image_base, state.game.image_size))
        return false;
    if (state.is_exec && !state.is_exec(exists_method))
        return false;

    EntityPoolVec3 decoded{};
    if (!decode_entity_packed_coords(entity_bytes.data(), entity_bytes.size(), decoded))
        return false;

    // Re-read slot generation/state word to reject slots recycled concurrently.
    uint32_t current_state = 0u;
    if (!reader.read(slot_addr, current_state) || current_state != slot_state)
        return false;

    out_pos = decoded;
    return true;
}

bool find_door_record(const DoorNativesState& state,
                      const RawDoorTableHeader& header,
                      uint64_t door_id,
                      DoorWalkReader& reader,
                      std::array<uint8_t, door_record_probe_bytes>& out_bytes) noexcept
{
    if (door_id == 0u)
        return false;

    const uint8_t target_ctrl = static_cast<uint8_t>(door_id & 0x7Fu);
    auto probe_group = [&](uint32_t group_index) noexcept -> bool {
        if (state.disabled.load(std::memory_order_acquire))
            return false;
        const uintptr_t group_addr =
            header.groups + static_cast<uintptr_t>(group_index) * sizeof(RawDoorTableGroup);
        RawDoorTableGroup group{};
        if (!reader.read(group_addr, group))
            return false;

        for (std::size_t j = 0u; j < door_table_group_slots; ++j) {
            if (group.ctrl[j] != target_ctrl)
                continue;
            if (group.slots[j].id != door_id)
                continue;
            if (read_valid_door_record(state, door_id, group.slots[j].record_ptr, reader,
                                       out_bytes)) {
                return true;
            }
        }
        return false;
    };

    // Fast-path Swiss-table candidate group probes, followed by a bounded fallback scan
    // over remaining groups so lookups never miss due to unknown H1 mixing or tombstones.
    const uint32_t group_mask = header.group_count - 1u;
    const uint32_t g0 = static_cast<uint32_t>((door_id >> 7u) & group_mask);
    if (probe_group(g0))
        return true;

    const uint32_t g1 = static_cast<uint32_t>(door_id & group_mask);
    if (g1 != g0 && probe_group(g1))
        return true;

    for (uint32_t g = 0u; g < header.group_count; ++g) {
        if (state.disabled.load(std::memory_order_acquire))
            return false;
        if (g == g0 || g == g1)
            continue;
        if (probe_group(g))
            return true;
    }
    return false;
}

template <typename Callback>
void for_each_valid_door(const DoorNativesState& state,
                         const RawDoorTableHeader& header,
                         DoorWalkReader& reader,
                         Callback&& on_door) noexcept
{
    std::array<uint8_t, door_record_probe_bytes> record_bytes{};
    for (uint32_t g = 0u; g < header.group_count; ++g) {
        if (state.disabled.load(std::memory_order_acquire))
            return;
        const uintptr_t group_addr =
            header.groups + static_cast<uintptr_t>(g) * sizeof(RawDoorTableGroup);
        RawDoorTableGroup group{};
        if (!reader.read(group_addr, group))
            continue;

        for (std::size_t j = 0u; j < door_table_group_slots; ++j) {
            if (state.disabled.load(std::memory_order_acquire))
                return;
            const uint8_t ctrl = group.ctrl[j];
            const uint64_t id = group.slots[j].id;
            if (!door_ctrl_matches_id(ctrl, id))
                continue;
            if (!read_valid_door_record(state, id, group.slots[j].record_ptr, reader, record_bytes))
                continue;
            if (!on_door(id, record_bytes))
                return;
        }
    }
}

struct ThreadDoorSnapshot {
    const DoorNativesState* owner = nullptr;
    std::vector<uint64_t> ids{};

    void clear() noexcept
    {
        owner = nullptr;
        ids.clear();
    }
};

thread_local ThreadDoorSnapshot g_thread_door_snapshot{};

DoorWalkReader make_reader(DoorNativesState& state) noexcept
{
    DoorWalkReader reader{};
    reader.custom = state.read_bytes;
    reader.disabled = &state.disabled;
    reader.on_fault = state.on_fault;
    return reader;
}

vise_status_t door_get_count_native(void* user, NativeCallContext& ctx) noexcept
{
    ctx.set_return_i32(0);
    auto* const state = static_cast<DoorNativesState*>(user);
    if (!ready_for_call(state))
        return VISE_ERR_UNAVAILABLE;

    DoorWalkReader reader = make_reader(*state);
    RawDoorTableHeader header{};
    if (!read_table_header_with_reader(*state, reader, header))
        return VISE_OK;

    int32_t live_count = 0;
    for_each_valid_door(*state, header, reader,
                        [&](uint64_t, const std::array<uint8_t, door_record_probe_bytes>&) noexcept
                            -> bool {
                            ++live_count;
                            return true;
                        });

    if (state->disabled.load(std::memory_order_acquire)) {
        ctx.set_return_i32(0);
        return VISE_OK;
    }

    ctx.set_return_i32(live_count);
    return VISE_OK;
}

vise_status_t door_snapshot_native(void* user, NativeCallContext& ctx) noexcept
{
    ctx.set_return_i32(0);
    auto* const state = static_cast<DoorNativesState*>(user);
    if (!ready_for_call(state))
        return VISE_ERR_UNAVAILABLE;

    if (g_thread_door_snapshot.owner != state)
        g_thread_door_snapshot.clear();
    g_thread_door_snapshot.owner = state;
    g_thread_door_snapshot.ids.clear();

    DoorWalkReader reader = make_reader(*state);
    RawDoorTableHeader header{};
    if (!read_table_header_with_reader(*state, reader, header))
        return VISE_OK;

    const std::size_t configured_cap =
        state->max_snapshot_entries == 0u ? door_max_snapshot : state->max_snapshot_entries;
    const std::size_t cap = std::min<std::size_t>(configured_cap, door_max_snapshot);

    try {
        bool oom = false;
        for_each_valid_door(
            *state, header, reader,
            [&](uint64_t id, const std::array<uint8_t, door_record_probe_bytes>&) noexcept -> bool {
                if (g_thread_door_snapshot.ids.size() >= cap ||
                    state->disabled.load(std::memory_order_acquire)) {
                    return false;
                }
                try {
                    g_thread_door_snapshot.ids.push_back(id);
                } catch (...) {
                    oom = true;
                    return false;
                }
                return g_thread_door_snapshot.ids.size() < cap;
            });
        if (oom) {
            g_thread_door_snapshot.ids.clear();
            return VISE_ERR_OUT_OF_MEMORY;
        }
    } catch (...) {
        g_thread_door_snapshot.ids.clear();
        return VISE_ERR_OUT_OF_MEMORY;
    }

    if (state->disabled.load(std::memory_order_acquire)) {
        g_thread_door_snapshot.ids.clear();
        return VISE_OK;
    }

    ctx.set_return_i32(static_cast<int32_t>(g_thread_door_snapshot.ids.size()));
    return VISE_OK;
}

vise_status_t door_snapshot_at_native(void* user, NativeCallContext& ctx) noexcept
{
    ctx.set_return_u64(0u, 0u);
    auto* const state = static_cast<DoorNativesState*>(user);
    if (!ready_for_call(state))
        return VISE_ERR_UNAVAILABLE;
    if (ctx.arg_count < 1u)
        return VISE_OK;

    const int32_t index = ctx.arg_i32(0);
    if (index < 0 || g_thread_door_snapshot.owner != state)
        return VISE_OK;

    const auto idx = static_cast<std::size_t>(index);
    if (idx >= g_thread_door_snapshot.ids.size())
        return VISE_OK;

    ctx.set_return_u64(g_thread_door_snapshot.ids[idx], 0u);
    return VISE_OK;
}

vise_status_t door_get_info_native(void* user, NativeCallContext& ctx) noexcept
{
    ctx.set_return_u64(0u, 0u);
    ctx.set_return_u64(0u, 1u);
    ctx.set_return_f32(0.0f, 2u);
    ctx.set_return_f32(0.0f, 3u);

    auto* const state = static_cast<DoorNativesState*>(user);
    if (!ready_for_call(state))
        return VISE_ERR_UNAVAILABLE;
    if (ctx.arg_count < 1u)
        return VISE_OK;

    const uint64_t door_id = ctx.arg_u64(0);
    if (door_id == 0u)
        return VISE_OK;

    DoorWalkReader reader = make_reader(*state);
    RawDoorTableHeader header{};
    if (!read_table_header_with_reader(*state, reader, header))
        return VISE_OK;

    std::array<uint8_t, door_record_probe_bytes> record_bytes{};
    if (!find_door_record(*state, header, door_id, reader, record_bytes))
        return VISE_OK;

    DoorInfo info{};
    if (!parse_door_record_info(record_bytes.data(), record_bytes.size(), info))
        return VISE_OK;

    ctx.set_return_u64(1u, 0u);
    ctx.set_return_u64(static_cast<uint64_t>(info.flags), 1u);
    ctx.set_return_f32(info.open_ratio, 2u);
    ctx.set_return_f32(info.target_ratio, 3u);
    return VISE_OK;
}

vise_status_t door_get_pos_native(void* user, NativeCallContext& ctx) noexcept
{
    ctx.set_return_u64(0u, 0u);
    ctx.set_return_u64(0u, 1u);
    ctx.set_return_u64(0u, 2u);

    auto* const state = static_cast<DoorNativesState*>(user);
    if (!ready_for_call(state))
        return VISE_ERR_UNAVAILABLE;
    if (ctx.arg_count < 1u)
        return VISE_OK;

    const uint64_t door_id = ctx.arg_u64(0);
    if (door_id == 0u)
        return VISE_OK;

    DoorWalkReader reader = make_reader(*state);
    RawDoorTableHeader header{};
    if (!read_table_header_with_reader(*state, reader, header))
        return VISE_OK;

    std::array<uint8_t, door_record_probe_bytes> record_bytes{};
    if (!find_door_record(*state, header, door_id, reader, record_bytes))
        return VISE_OK;

    uint32_t obj_handle = door_unstreamed_object_handle;
    std::memcpy(&obj_handle, record_bytes.data() + door_record_object_handle_offset,
                sizeof(obj_handle));
    if (obj_handle == door_unstreamed_object_handle)
        return VISE_OK;

    RawEntityPoolHeader obj_pool{};
    if (!read_object_pool_header(*state, reader, obj_pool))
        return VISE_OK;

    EntityPoolVec3 pos{};
    if (!resolve_door_object_pos(*state, obj_pool, obj_handle, reader, pos))
        return VISE_OK;

    const uint32_t bx = std::bit_cast<uint32_t>(pos.x);
    const uint32_t by = std::bit_cast<uint32_t>(pos.y);
    const uint32_t bz = std::bit_cast<uint32_t>(pos.z);
    ctx.set_return_u64(1u, 0u);
    ctx.set_return_u64(static_cast<uint64_t>(bx) | (static_cast<uint64_t>(by) << 32u), 1u);
    ctx.set_return_u64(static_cast<uint64_t>(bz), 2u);
    return VISE_OK;
}

vise_status_t door_find_nearest_native(void* user, NativeCallContext& ctx) noexcept
{
    ctx.set_return_u64(0u, 0u);
    auto* const state = static_cast<DoorNativesState*>(user);
    if (!ready_for_call(state))
        return VISE_ERR_UNAVAILABLE;
    if (ctx.arg_count < 4u)
        return VISE_OK;

    const float qx = ctx.arg_f32(0);
    const float qy = ctx.arg_f32(1);
    const float qz = ctx.arg_f32(2);
    const float max_radius = ctx.arg_f32(3);
    if (!std::isfinite(qx) || !std::isfinite(qy) || !std::isfinite(qz) ||
        !std::isfinite(max_radius) || max_radius <= 0.0f) {
        return VISE_OK;
    }

    DoorWalkReader reader = make_reader(*state);
    RawDoorTableHeader header{};
    if (!read_table_header_with_reader(*state, reader, header))
        return VISE_OK;

    RawEntityPoolHeader obj_pool{};
    if (!read_object_pool_header(*state, reader, obj_pool))
        return VISE_OK;

    const double max_radius_sq =
        static_cast<double>(max_radius) * static_cast<double>(max_radius);
    double best_dist_sq = max_radius_sq;
    bool found = false;
    uint64_t best_id = 0u;

    for_each_valid_door(
        *state, header, reader,
        [&](uint64_t id, const std::array<uint8_t, door_record_probe_bytes>& record_bytes) noexcept
            -> bool {
            if (state->disabled.load(std::memory_order_acquire))
                return false;

            uint32_t obj_handle = door_unstreamed_object_handle;
            std::memcpy(&obj_handle, record_bytes.data() + door_record_object_handle_offset,
                        sizeof(obj_handle));
            if (obj_handle == door_unstreamed_object_handle)
                return true;

            EntityPoolVec3 pos{};
            if (!resolve_door_object_pos(*state, obj_pool, obj_handle, reader, pos))
                return !state->disabled.load(std::memory_order_acquire);

            const double dx = static_cast<double>(pos.x) - static_cast<double>(qx);
            const double dy = static_cast<double>(pos.y) - static_cast<double>(qy);
            const double dz = static_cast<double>(pos.z) - static_cast<double>(qz);
            const double dist_sq = dx * dx + dy * dy + dz * dz;
            if (!std::isfinite(dist_sq))
                return true;
            if (found ? (dist_sq >= best_dist_sq) : (dist_sq > best_dist_sq))
                return true;

            best_dist_sq = dist_sq;
            best_id = id;
            found = true;
            return true;
        });

    if (found && !state->disabled.load(std::memory_order_acquire))
        ctx.set_return_u64(best_id, 0u);
    return VISE_OK;
}

} // namespace

bool resolve_door_natives(uint64_t image_base,
                          uint32_t image_size,
                          DoorNativesGame& out) noexcept
{
    out = {};
    if (image_base < kMinValidPtr || image_size < door_natives_min_image_size)
        return false;
    if (image_base > (std::numeric_limits<uintptr_t>::max)() - static_cast<uint64_t>(image_size))
        return false;

    const auto rva_fits = [image_size](uintptr_t rva, std::size_t bytes) noexcept -> bool {
        return bytes <= static_cast<std::size_t>(image_size) &&
               rva <= static_cast<uintptr_t>(image_size) - bytes;
    };
    if (!rva_fits(door_table_rva, sizeof(RawDoorTableHeader)) ||
        !rva_fits(entity_pool_object_ptr_rva, sizeof(uintptr_t))) {
        return false;
    }

    const auto base = static_cast<uintptr_t>(image_base);
    out.image_base = image_base;
    out.image_size = image_size;
    out.door_table_addr = base + door_table_rva;
    out.object_pool_ptr_addr = base + entity_pool_object_ptr_rva;
    return true;
}

bool decode_half_float_checked(uint16_t bits, float& out) noexcept
{
    const uint32_t sign = (static_cast<uint32_t>(bits) >> 15u) & 0x1u;
    const uint32_t exp = (static_cast<uint32_t>(bits) >> 10u) & 0x1Fu;
    const uint32_t mant = static_cast<uint32_t>(bits) & 0x3FFu;

    if (exp == 0x1Fu) {
        // Inf or NaN -> normalize safely to 0.0f.
        out = 0.0f;
        return false;
    }

    if (exp == 0u) {
        if (mant == 0u) {
            // Preserve +0.0f / -0.0f.
            out = std::bit_cast<float>(sign << 31u);
            return true;
        }
        // IEEE binary16 subnormal: (-1)^sign * mant * 2^(-24).
        uint32_t norm_mant = mant;
        int32_t norm_exp = -14;
        while ((norm_mant & 0x400u) == 0u) {
            norm_mant <<= 1u;
            --norm_exp;
        }
        norm_mant &= 0x3FFu;
        const uint32_t f32_exp = static_cast<uint32_t>(norm_exp + 127);
        const uint32_t f32_bits = (sign << 31u) | (f32_exp << 23u) | (norm_mant << 13u);
        out = std::bit_cast<float>(f32_bits);
        return true;
    }

    // Normal IEEE binary16 value.
    const uint32_t f32_exp = exp + (127u - 15u);
    const uint32_t f32_bits = (sign << 31u) | (f32_exp << 23u) | (mant << 13u);
    out = std::bit_cast<float>(f32_bits);
    return true;
}

float decode_half_float(uint16_t bits) noexcept
{
    float out = 0.0f;
    (void)decode_half_float_checked(bits, out);
    return out;
}

bool door_ctrl_matches_id(uint8_t ctrl, uint64_t door_id) noexcept
{
    return door_id != 0u && (ctrl & 0x80u) == 0u && ctrl == static_cast<uint8_t>(door_id & 0x7Fu);
}

bool parse_door_record_info(const uint8_t* record_bytes,
                            std::size_t len,
                            DoorInfo& out) noexcept
{
    out = {};
    if (!record_bytes || len < door_record_probe_bytes)
        return false;

    uint32_t flags = 0u;
    uint16_t open_e4_bits = 0u;
    uint16_t open_ea_bits = 0u;
    uint16_t target_ee_bits = 0u;
    std::memcpy(&flags, record_bytes + door_record_flags_offset, sizeof(flags));
    std::memcpy(&open_e4_bits, record_bytes + door_record_open_ratio_e4_offset,
                sizeof(open_e4_bits));
    std::memcpy(&open_ea_bits, record_bytes + door_record_open_ratio_ea_offset,
                sizeof(open_ea_bits));
    std::memcpy(&target_ee_bits, record_bytes + door_record_target_ratio_ee_offset,
                sizeof(target_ee_bits));

    float open_ratio = 0.0f;
    if (!decode_half_float_checked(open_ea_bits, open_ratio))
        open_ratio = decode_half_float(open_e4_bits);
    const float target_ratio = decode_half_float(target_ee_bits);

    out.flags = flags;
    out.open_ratio = open_ratio;
    out.target_ratio = target_ratio;
    return true;
}

bool read_door_table_header(const DoorNativesState& state, RawDoorTableHeader& out) noexcept
{
    DoorWalkReader reader{};
    reader.custom = state.read_bytes;
    reader.on_fault = state.on_fault;
    return read_table_header_with_reader(state, reader, out);
}

void clear_thread_door_snapshot() noexcept
{
    g_thread_door_snapshot.clear();
}

vise_status_t register_door_natives(NativeRegistry& registry, DoorNativesState& state)
{
    struct Entry {
        uint64_t hash;
        NativeHandler fn;
        const char* name;
    };
    const std::array<Entry, 6> entries{{
        {door_get_count_hash, &door_get_count_native, door_get_count_name},
        {door_snapshot_hash, &door_snapshot_native, door_snapshot_name},
        {door_snapshot_at_hash, &door_snapshot_at_native, door_snapshot_at_name},
        {door_get_info_hash, &door_get_info_native, door_get_info_name},
        {door_get_pos_hash, &door_get_pos_native, door_get_pos_name},
        {door_find_nearest_hash, &door_find_nearest_native, door_find_nearest_name},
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
