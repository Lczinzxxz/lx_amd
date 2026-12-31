#include <vise/entity_pools.hpp>

#include <algorithm>
#include <array>
#include <cmath>
#include <cstring>
#include <limits>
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

// Where invoke_guarded catches an access violation (MSVC's SEH), the copy itself
// is the check. VirtualQuery walks the whole run of equal pages around the
// address: with a runner that keeps the title's memory in one block of several
// gigabytes, one snapshot of the vehicles took a large part of a frame.
#if defined(_WIN32) && !defined(_MSC_VER)
#define VISE_ENTITY_POOLS_QUERY_MEMORY 1
#else
#define VISE_ENTITY_POOLS_QUERY_MEMORY 0
#endif

namespace vise::core {
namespace {

constexpr uintptr_t kMinValidPtr = 0x10000u;
#if VISE_ENTITY_POOLS_QUERY_MEMORY
constexpr uintptr_t kMaxUserAddr = 0x00007FFFFFFEFFFFull;
#endif
constexpr std::size_t kPageBytes = 0x1000u;
constexpr std::size_t kMaxSlotChunkCount = kPageBytes / sizeof(uint32_t);
constexpr uint32_t kMinEntityStride = 0x80u;
constexpr uint32_t kMaxEntityStride = 0x4000u;
constexpr float kMaxWorldXY = 65536.0f;
constexpr float kMaxWorldZ = 16384.0f;
constexpr std::size_t kPoolKindCount = 3u;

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

#if VISE_ENTITY_POOLS_QUERY_MEMORY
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
// custom state.read_bytes hooks are always invoked directly).
struct WalkReader {
    EntityPoolMemoryReadFn custom = nullptr;
#if VISE_ENTITY_POOLS_QUERY_MEMORY
    std::array<std::pair<uintptr_t, uintptr_t>, 4> regions{};
    std::size_t cursor = 0u;
#endif
    // The method last found to be code: entities of one kind mostly share it.
    uintptr_t known_method = 0u;

    bool read_bytes(uintptr_t addr, void* dst, std::size_t size) noexcept
    {
        if (!dst || size == 0u || addr < kMinValidPtr ||
            addr > (std::numeric_limits<uintptr_t>::max)() - size) {
            return false;
        }
        if (custom)
            return custom(addr, dst, size);

#if VISE_ENTITY_POOLS_QUERY_MEMORY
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
#if VISE_ENTITY_POOLS_QUERY_MEMORY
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

struct EntityToGuidCall {
    void (VISE_GAME_CALL *fn)(void*, EntityPoolHandle*, int) = nullptr;
    void* entity = nullptr;
    EntityPoolHandle out{};
};

void entity_to_guid_thunk(void* user)
{
    auto& call = *static_cast<EntityToGuidCall*>(user);
    call.fn(call.entity, &call.out, 2);
}

struct ResolveGuidCall {
    EntityPoolHandle guid{};
    uintptr_t (VISE_GAME_CALL *fn)(const EntityPoolHandle*) = nullptr;
    uintptr_t result = 0u;
};

void resolve_guid_thunk(void* user)
{
    auto& call = *static_cast<ResolveGuidCall*>(user);
    call.result = call.fn(&call.guid);
}

bool parse_pool_kind(int32_t raw_kind, EntityPoolKind& out_kind) noexcept
{
    switch (raw_kind) {
    case 0:
        out_kind = EntityPoolKind::ped;
        return true;
    case 1:
        out_kind = EntityPoolKind::vehicle;
        return true;
    case 2:
        out_kind = EntityPoolKind::object;
        return true;
    default:
        return false;
    }
}

std::size_t kind_index(EntityPoolKind kind) noexcept
{
    return static_cast<std::size_t>(kind);
}

uintptr_t pool_ptr_addr_for_kind(const EntityPoolsGame& game, EntityPoolKind kind) noexcept
{
    switch (kind) {
    case EntityPoolKind::ped:
        return game.ped_pool_ptr_addr;
    case EntityPoolKind::vehicle:
        return game.vehicle_pool_ptr_addr;
    case EntityPoolKind::object:
        return game.object_pool_ptr_addr;
    }
    return 0u;
}

uint32_t max_capacity_for_kind(EntityPoolKind kind) noexcept
{
    switch (kind) {
    case EntityPoolKind::ped:
        return entity_pool_max_ped_capacity;
    case EntityPoolKind::vehicle:
        return entity_pool_max_vehicle_capacity;
    case EntityPoolKind::object:
        return entity_pool_max_object_capacity;
    }
    return 0u;
}

uint8_t expected_entity_type(EntityPoolKind kind) noexcept
{
    switch (kind) {
    case EntityPoolKind::ped:
        return entity_type_ped;
    case EntityPoolKind::vehicle:
        return entity_type_vehicle;
    case EntityPoolKind::object:
        return entity_type_object;
    }
    return 0u;
}

bool ready_for_call(const EntityPoolsNative* state) noexcept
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

bool read_pool_header_with_reader(const EntityPoolsNative& state,
                                  EntityPoolKind kind,
                                  WalkReader& reader,
                                  RawEntityPoolHeader& out) noexcept
{
    out = {};
    const uintptr_t ptr_addr = pool_ptr_addr_for_kind(state.game, kind);
    if (ptr_addr < kMinValidPtr)
        return false;

    uintptr_t pool_ptr = 0u;
    if (!reader.read(ptr_addr, pool_ptr) || pool_ptr < kMinValidPtr)
        return false;

    RawEntityPoolHeader header{};
    if (!reader.read(pool_ptr, header))
        return false;

    const uint32_t max_cap = max_capacity_for_kind(kind);
    if (header.storage < kMinValidPtr || header.slots < kMinValidPtr ||
        header.stride < kMinEntityStride || header.stride > kMaxEntityStride ||
        header.capacity == 0u || header.capacity > max_cap || header.mask == 0u) {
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

bool read_valid_entity_header(const EntityPoolsNative& state,
                              EntityPoolKind kind,
                              uintptr_t entity_addr,
                              WalkReader& reader,
                              std::array<uint8_t, entity_header_probe_bytes>& out_bytes) noexcept
{
    if (!reader.read_bytes(entity_addr, out_bytes.data(), out_bytes.size()))
        return false;

    uintptr_t vtable = 0u;
    uintptr_t archetype = 0u;
    std::memcpy(&vtable, out_bytes.data() + entity_vtable_offset, sizeof(vtable));
    std::memcpy(&archetype, out_bytes.data() + entity_archetype_offset, sizeof(archetype));
    const uint8_t ent_type = out_bytes[entity_type_offset];

    if (ent_type != expected_entity_type(kind))
        return false;
    if (archetype < kMinValidPtr || vtable < kMinValidPtr)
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
    if (state.is_exec && exists_method != reader.known_method) {
        if (!state.is_exec(exists_method))
            return false;
        reader.known_method = exists_method;
    }

    return true;
}

bool resolve_entity_handle(EntityPoolsNative& state,
                           uintptr_t entity_addr,
                           uintptr_t slots_base,
                           uint32_t slot_index,
                           uint32_t expected_slot_state,
                           WalkReader& reader,
                           EntityPoolHandle& out_handle) noexcept
{
    out_handle = {};
    if (!state.game.entity_to_guid || state.disabled.load(std::memory_order_acquire))
        return false;

    EntityToGuidCall to_guid_call{
        state.game.entity_to_guid,
        reinterpret_cast<void*>(entity_addr),
        {},
    };
    const FaultReport to_guid_fault = invoke_guarded(entity_to_guid_thunk, &to_guid_call);
    if (to_guid_fault.faulted) {
        state.disabled.store(true, std::memory_order_release);
        if (state.on_fault) {
            state.on_fault("entity_to_guid",
                           reinterpret_cast<const void*>(state.game.entity_to_guid),
                           to_guid_fault);
        }
        return false;
    }

    if (!entity_guid_is_sane(to_guid_call.out))
        return false;

    if (state.game.resolve_guid) {
        ResolveGuidCall resolve_call{to_guid_call.out, state.game.resolve_guid, 0u};
        const FaultReport resolve_fault = invoke_guarded(resolve_guid_thunk, &resolve_call);
        if (resolve_fault.faulted) {
            state.disabled.store(true, std::memory_order_release);
            if (state.on_fault) {
                state.on_fault("resolve_guid",
                               reinterpret_cast<const void*>(state.game.resolve_guid),
                               resolve_fault);
            }
            return false;
        }
        if (resolve_call.result != entity_addr)
            return false;
    }

    // Re-read slot generation/state word to reject slots recycled concurrently.
    uint32_t current_state = 0u;
    const uintptr_t slot_addr =
        slots_base + static_cast<uintptr_t>(slot_index) * sizeof(uint32_t);
    if (!reader.read(slot_addr, current_state) || current_state != expected_slot_state)
        return false;

    out_handle = to_guid_call.out;
    return true;
}

// Walks `header.slots` in page-bounded 4 KiB chunks so an unreadable page skips
// only its own slots instead of aborting the entire pool walk.
template <typename Callback>
void for_each_occupied_slot(const RawEntityPoolHeader& header,
                            WalkReader& reader,
                            Callback&& on_occupied) noexcept
{
    std::array<uint32_t, kMaxSlotChunkCount> chunk{};
    uint32_t index = 0u;
    while (index < header.capacity) {
        const uintptr_t chunk_addr =
            header.slots + static_cast<uintptr_t>(index) * sizeof(uint32_t);
        const std::size_t bytes_to_page_end = kPageBytes - (chunk_addr & (kPageBytes - 1u));
        std::size_t page_slots = bytes_to_page_end / sizeof(uint32_t);
        if (page_slots == 0u)
            page_slots = 1u;
        const uint32_t remaining = header.capacity - index;
        const std::size_t capped_slots =
            std::min<std::size_t>(static_cast<std::size_t>(remaining), page_slots);
        const uint32_t count =
            static_cast<uint32_t>(std::min<std::size_t>(capped_slots, chunk.size()));

        if (reader.read_bytes(chunk_addr, chunk.data(),
                              static_cast<std::size_t>(count) * sizeof(uint32_t))) {
            for (uint32_t j = 0u; j < count; ++j) {
                const uint32_t slot_state = chunk[j];
                if (!pool_slot_is_occupied(slot_state, header.mask))
                    continue;
                if (!on_occupied(index + j, slot_state))
                    return;
            }
        } else if (reader.custom != nullptr && count > 1u) {
            // Custom memory readers (e.g. unit tests) may poison individual slot addresses
            // inside an otherwise readable chunk; probe per-slot so valid neighbors survive.
            for (uint32_t j = 0u; j < count; ++j) {
                uint32_t slot_state = 0u;
                const uintptr_t elem_addr =
                    chunk_addr + static_cast<uintptr_t>(j) * sizeof(uint32_t);
                if (!reader.read(elem_addr, slot_state))
                    continue;
                if (!pool_slot_is_occupied(slot_state, header.mask))
                    continue;
                if (!on_occupied(index + j, slot_state))
                    return;
            }
        }

        index += count;
    }
}

struct ThreadEntityPoolSnapshots {
    const EntityPoolsNative* owner = nullptr;
    std::array<std::vector<EntityPoolHandle>, kPoolKindCount> buckets{};

    void clear_all() noexcept
    {
        owner = nullptr;
        for (auto& bucket : buckets)
            bucket.clear();
    }
};

thread_local ThreadEntityPoolSnapshots g_thread_snapshots{};

vise_status_t pool_get_capacity_native(void* user, NativeCallContext& ctx) noexcept
{
    ctx.set_return_i32(0);
    auto* const state = static_cast<EntityPoolsNative*>(user);
    if (!ready_for_call(state))
        return VISE_ERR_UNAVAILABLE;
    EntityPoolKind kind = EntityPoolKind::ped;
    if (ctx.arg_count < 1u || !parse_pool_kind(ctx.arg_i32(0), kind))
        return VISE_OK;

    WalkReader reader{state->read_bytes};
    RawEntityPoolHeader header{};
    if (!read_pool_header_with_reader(*state, kind, reader, header))
        return VISE_OK;

    ctx.set_return_i32(static_cast<int32_t>(header.capacity));
    return VISE_OK;
}

vise_status_t pool_get_count_native(void* user, NativeCallContext& ctx) noexcept
{
    ctx.set_return_i32(0);
    auto* const state = static_cast<EntityPoolsNative*>(user);
    if (!ready_for_call(state))
        return VISE_ERR_UNAVAILABLE;
    EntityPoolKind kind = EntityPoolKind::ped;
    if (ctx.arg_count < 1u || !parse_pool_kind(ctx.arg_i32(0), kind))
        return VISE_OK;

    WalkReader reader{state->read_bytes};
    RawEntityPoolHeader header{};
    if (!read_pool_header_with_reader(*state, kind, reader, header))
        return VISE_OK;

    int32_t live_count = 0;
    std::array<uint8_t, entity_header_probe_bytes> entity_bytes{};
    for_each_occupied_slot(header, reader, [&](uint32_t slot_index, uint32_t) noexcept -> bool {
        const uintptr_t entity_addr =
            header.storage + static_cast<uintptr_t>(slot_index) * header.stride;
        if (read_valid_entity_header(*state, kind, entity_addr, reader, entity_bytes))
            ++live_count;
        return true;
    });

    ctx.set_return_i32(live_count);
    return VISE_OK;
}

vise_status_t pool_snapshot_native(void* user, NativeCallContext& ctx) noexcept
{
    ctx.set_return_i32(0);
    auto* const state = static_cast<EntityPoolsNative*>(user);
    if (!ready_for_call(state))
        return VISE_ERR_UNAVAILABLE;
    EntityPoolKind kind = EntityPoolKind::ped;
    if (ctx.arg_count < 1u || !parse_pool_kind(ctx.arg_i32(0), kind))
        return VISE_OK;

    if (g_thread_snapshots.owner != state)
        g_thread_snapshots.clear_all();
    g_thread_snapshots.owner = state;
    auto& bucket = g_thread_snapshots.buckets[kind_index(kind)];
    bucket.clear();

    WalkReader reader{state->read_bytes};
    RawEntityPoolHeader header{};
    if (!read_pool_header_with_reader(*state, kind, reader, header))
        return VISE_OK;
    if (!state->game.entity_to_guid)
        return VISE_OK;

    const std::size_t configured_cap =
        state->max_snapshot_entries == 0u ? entity_pool_max_snapshot : state->max_snapshot_entries;
    const std::size_t bounded_cap =
        std::min<std::size_t>(configured_cap, entity_pool_max_snapshot);
    const std::size_t cap =
        std::min<std::size_t>(bounded_cap, static_cast<std::size_t>(header.capacity));

    try {
        std::array<uint8_t, entity_header_probe_bytes> entity_bytes{};
        bool oom = false;
        for_each_occupied_slot(
            header, reader, [&](uint32_t slot_index, uint32_t slot_state) noexcept -> bool {
                if (bucket.size() >= cap || state->disabled.load(std::memory_order_acquire))
                    return false;
                const uintptr_t entity_addr =
                    header.storage + static_cast<uintptr_t>(slot_index) * header.stride;
                if (!read_valid_entity_header(*state, kind, entity_addr, reader, entity_bytes))
                    return true;
                EntityPoolHandle handle{};
                if (!resolve_entity_handle(*state, entity_addr, header.slots, slot_index,
                                           slot_state, reader, handle)) {
                    return !state->disabled.load(std::memory_order_acquire);
                }
                try {
                    bucket.push_back(handle);
                } catch (...) {
                    oom = true;
                    return false;
                }
                return bucket.size() < cap;
            });
        if (oom) {
            bucket.clear();
            return VISE_ERR_OUT_OF_MEMORY;
        }
    } catch (...) {
        bucket.clear();
        return VISE_ERR_OUT_OF_MEMORY;
    }

    ctx.set_return_i32(static_cast<int32_t>(bucket.size()));
    return VISE_OK;
}

vise_status_t pool_snapshot_at_native(void* user, NativeCallContext& ctx) noexcept
{
    ctx.set_return_u64(0u, 0u);
    ctx.set_return_u64(0u, 1u);
    auto* const state = static_cast<EntityPoolsNative*>(user);
    if (!ready_for_call(state))
        return VISE_ERR_UNAVAILABLE;
    EntityPoolKind kind = EntityPoolKind::ped;
    if (ctx.arg_count < 2u || !parse_pool_kind(ctx.arg_i32(0), kind))
        return VISE_OK;

    const int32_t index = ctx.arg_i32(1);
    if (index < 0 || g_thread_snapshots.owner != state)
        return VISE_OK;

    const auto& bucket = g_thread_snapshots.buckets[kind_index(kind)];
    if (static_cast<std::size_t>(index) >= bucket.size())
        return VISE_OK;

    const EntityPoolHandle handle = bucket[static_cast<std::size_t>(index)];
    ctx.set_return_u64(handle.lo, 0u);
    ctx.set_return_u64(handle.hi, 1u);
    return VISE_OK;
}

vise_status_t pool_find_nearest_native(void* user, NativeCallContext& ctx) noexcept
{
    ctx.set_return_u64(0u, 0u);
    ctx.set_return_u64(0u, 1u);
    auto* const state = static_cast<EntityPoolsNative*>(user);
    if (!ready_for_call(state))
        return VISE_ERR_UNAVAILABLE;
    EntityPoolKind kind = EntityPoolKind::ped;
    if (ctx.arg_count < 5u || !parse_pool_kind(ctx.arg_i32(0), kind))
        return VISE_OK;

    const float qx = ctx.arg_f32(1);
    const float qy = ctx.arg_f32(2);
    const float qz = ctx.arg_f32(3);
    const float max_radius = ctx.arg_f32(4);
    if (!std::isfinite(qx) || !std::isfinite(qy) || !std::isfinite(qz) ||
        !std::isfinite(max_radius) || max_radius <= 0.0f) {
        return VISE_OK;
    }

    EntityPoolHandle exclude{};
    if (ctx.arg_count >= 7u) {
        exclude.lo = ctx.arg_u64(5);
        exclude.hi = ctx.arg_u64(6);
    }

    WalkReader reader{state->read_bytes};
    RawEntityPoolHeader header{};
    if (!read_pool_header_with_reader(*state, kind, reader, header) ||
        !state->game.entity_to_guid) {
        return VISE_OK;
    }

    const double max_radius_sq =
        static_cast<double>(max_radius) * static_cast<double>(max_radius);
    double best_dist_sq = max_radius_sq;
    bool found = false;
    EntityPoolHandle best_handle{};

    std::array<uint8_t, entity_header_probe_bytes> entity_bytes{};
    for_each_occupied_slot(
        header, reader, [&](uint32_t slot_index, uint32_t slot_state) noexcept -> bool {
            if (state->disabled.load(std::memory_order_acquire))
                return false;
            const uintptr_t entity_addr =
                header.storage + static_cast<uintptr_t>(slot_index) * header.stride;
            if (!read_valid_entity_header(*state, kind, entity_addr, reader, entity_bytes))
                return true;

            EntityPoolVec3 pos{};
            if (!decode_entity_packed_coords(entity_bytes.data(), entity_bytes.size(), pos))
                return true;

            const double dx = static_cast<double>(pos.x) - static_cast<double>(qx);
            const double dy = static_cast<double>(pos.y) - static_cast<double>(qy);
            const double dz = static_cast<double>(pos.z) - static_cast<double>(qz);
            const double dist_sq = dx * dx + dy * dy + dz * dz;
            if (!std::isfinite(dist_sq))
                return true;
            if (found ? (dist_sq >= best_dist_sq) : (dist_sq > best_dist_sq))
                return true;

            EntityPoolHandle handle{};
            if (!resolve_entity_handle(*state, entity_addr, header.slots, slot_index, slot_state,
                                       reader, handle)) {
                return !state->disabled.load(std::memory_order_acquire);
            }
            if (exclude.valid() && handle == exclude)
                return true;

            best_dist_sq = dist_sq;
            best_handle = handle;
            found = true;
            return true;
        });

    if (found) {
        ctx.set_return_u64(best_handle.lo, 0u);
        ctx.set_return_u64(best_handle.hi, 1u);
    }
    return VISE_OK;
}

vise_status_t pool_count_in_radius_native(void* user, NativeCallContext& ctx) noexcept
{
    ctx.set_return_i32(0);
    auto* const state = static_cast<EntityPoolsNative*>(user);
    if (!ready_for_call(state))
        return VISE_ERR_UNAVAILABLE;
    EntityPoolKind kind = EntityPoolKind::ped;
    if (ctx.arg_count < 5u || !parse_pool_kind(ctx.arg_i32(0), kind))
        return VISE_OK;

    const float qx = ctx.arg_f32(1);
    const float qy = ctx.arg_f32(2);
    const float qz = ctx.arg_f32(3);
    const float radius = ctx.arg_f32(4);
    if (!std::isfinite(qx) || !std::isfinite(qy) || !std::isfinite(qz) ||
        !std::isfinite(radius) || radius <= 0.0f) {
        return VISE_OK;
    }

    WalkReader reader{state->read_bytes};
    RawEntityPoolHeader header{};
    if (!read_pool_header_with_reader(*state, kind, reader, header))
        return VISE_OK;

    const double radius_sq = static_cast<double>(radius) * static_cast<double>(radius);
    int32_t matches = 0;

    std::array<uint8_t, entity_header_probe_bytes> entity_bytes{};
    for_each_occupied_slot(
        header, reader, [&](uint32_t slot_index, uint32_t slot_state) noexcept -> bool {
            if (state->disabled.load(std::memory_order_acquire))
                return false;
            const uintptr_t entity_addr =
                header.storage + static_cast<uintptr_t>(slot_index) * header.stride;
            if (!read_valid_entity_header(*state, kind, entity_addr, reader, entity_bytes))
                return true;

            EntityPoolVec3 pos{};
            if (!decode_entity_packed_coords(entity_bytes.data(), entity_bytes.size(), pos))
                return true;

            const double dx = static_cast<double>(pos.x) - static_cast<double>(qx);
            const double dy = static_cast<double>(pos.y) - static_cast<double>(qy);
            const double dz = static_cast<double>(pos.z) - static_cast<double>(qz);
            const double dist_sq = dx * dx + dy * dy + dz * dz;
            if (!std::isfinite(dist_sq) || dist_sq > radius_sq)
                return true;

            if (state->game.entity_to_guid) {
                EntityPoolHandle handle{};
                if (!resolve_entity_handle(*state, entity_addr, header.slots, slot_index,
                                           slot_state, reader, handle)) {
                    return !state->disabled.load(std::memory_order_acquire);
                }
            }
            ++matches;
            return true;
        });

    ctx.set_return_i32(matches);
    return VISE_OK;
}

} // namespace

bool resolve_entity_pools(uint64_t image_base,
                          uint32_t image_size,
                          EntityPoolsGame& out) noexcept
{
    out = {};
    if (image_base < kMinValidPtr || image_size < entity_pool_min_image_size)
        return false;
    if (image_base > (std::numeric_limits<uintptr_t>::max)() - static_cast<uint64_t>(image_size))
        return false;

    const auto rva_fits = [image_size](uintptr_t rva, std::size_t bytes) noexcept -> bool {
        return bytes <= static_cast<std::size_t>(image_size) &&
               rva <= static_cast<uintptr_t>(image_size) - bytes;
    };
    if (!rva_fits(entity_pool_ped_ptr_rva, sizeof(uintptr_t)) ||
        !rva_fits(entity_pool_vehicle_ptr_rva, sizeof(uintptr_t)) ||
        !rva_fits(entity_pool_object_ptr_rva, sizeof(uintptr_t)) ||
        !rva_fits(entity_to_guid_rva, 1u) ||
        !rva_fits(entity_guid_lookup_rva, 1u)) {
        return false;
    }

    const auto base = static_cast<uintptr_t>(image_base);
    out.image_base = image_base;
    out.image_size = image_size;
    out.ped_pool_ptr_addr = base + entity_pool_ped_ptr_rva;
    out.vehicle_pool_ptr_addr = base + entity_pool_vehicle_ptr_rva;
    out.object_pool_ptr_addr = base + entity_pool_object_ptr_rva;
    out.entity_to_guid = reinterpret_cast<void (VISE_GAME_CALL *)(void*, EntityPoolHandle*, int)>(
        base + entity_to_guid_rva);
    out.resolve_guid =
        reinterpret_cast<uintptr_t (VISE_GAME_CALL *)(const EntityPoolHandle*)>(base + entity_guid_lookup_rva);
    return true;
}

bool default_entity_pool_read(uintptr_t addr, void* dst, std::size_t size) noexcept
{
    if (!dst || size == 0u || addr < kMinValidPtr ||
        addr > (std::numeric_limits<uintptr_t>::max)() - size) {
        return false;
    }
#if VISE_ENTITY_POOLS_QUERY_MEMORY
    uintptr_t rbase = 0u;
    uintptr_t rend = 0u;
    if (!query_readable_span(addr, size, rbase, rend))
        return false;
#endif
    GuardedMemcpyArgs args{dst, reinterpret_cast<const void*>(addr), size};
    return !invoke_guarded(guarded_memcpy_thunk, &args).faulted;
}

bool pool_slot_is_occupied(uint32_t slot_state, uint32_t mask) noexcept
{
    return mask != 0u && (~slot_state & mask) == 0u;
}

uint32_t encode_pool_handle(uint32_t slot_index, uint32_t slot_state) noexcept
{
    return (slot_state & entity_pool_handle_gen_mask) | (slot_index & entity_pool_index_mask);
}

bool pool_handle_matches_slot(uint32_t pool_handle,
                              uint32_t capacity,
                              uint32_t slot_state,
                              uint32_t mask) noexcept
{
    const uint32_t idx = pool_handle & entity_pool_index_mask;
    if (idx >= capacity || !pool_slot_is_occupied(slot_state, mask))
        return false;
    return (slot_state & entity_pool_gen_mask) == (pool_handle & entity_pool_handle_gen_mask);
}

bool entity_guid_is_sane(EntityPoolHandle handle) noexcept
{
    if (!handle.valid() || handle.lo == ~0ull || handle.hi == ~0ull)
        return false;
    if (static_cast<uint32_t>(handle.lo) == 0xFFFFFFFFu ||
        static_cast<uint32_t>(handle.lo >> 32u) == 0xFFFFFFFFu ||
        static_cast<uint32_t>(handle.hi) == 0xFFFFFFFFu ||
        static_cast<uint32_t>(handle.hi >> 32u) == 0xFFFFFFFFu) {
        return false;
    }
    return true;
}

bool decode_entity_packed_coords(const uint8_t* entity_bytes,
                                 std::size_t len,
                                 EntityPoolVec3& out) noexcept
{
    out = {};
    if (!entity_bytes || len < entity_header_probe_bytes)
        return false;

    float lx = 0.0f;
    float ly = 0.0f;
    float lz = 0.0f;
    uint32_t sector = 0u;
    std::memcpy(&lx, entity_bytes + entity_packed_pos_offset, sizeof(lx));
    std::memcpy(&ly, entity_bytes + entity_packed_pos_offset + 4u, sizeof(ly));
    std::memcpy(&lz, entity_bytes + entity_packed_pos_offset + 8u, sizeof(lz));
    std::memcpy(&sector, entity_bytes + entity_packed_sector_offset, sizeof(sector));

    const auto sx = static_cast<int16_t>(sector & 0xFFFFu);
    const auto sy = static_cast<int16_t>((sector >> 16u) & 0xFFFFu);
    const float wx = lx + entity_pool_sector_size * static_cast<float>(sx);
    const float wy = ly + entity_pool_sector_size * static_cast<float>(sy);
    const float wz = lz;

    if (!std::isfinite(wx) || !std::isfinite(wy) || !std::isfinite(wz))
        return false;
    if (std::fabs(wx) > kMaxWorldXY || std::fabs(wy) > kMaxWorldXY || std::fabs(wz) > kMaxWorldZ)
        return false;

    out = EntityPoolVec3{wx, wy, wz};
    return true;
}

bool read_entity_pool_header(const EntityPoolsNative& state,
                             EntityPoolKind kind,
                             RawEntityPoolHeader& out) noexcept
{
    WalkReader reader{state.read_bytes};
    return read_pool_header_with_reader(state, kind, reader, out);
}

void clear_thread_entity_pool_snapshots() noexcept
{
    g_thread_snapshots.clear_all();
}

vise_status_t register_entity_pool_natives(NativeRegistry& registry, EntityPoolsNative& state)
{
    struct Entry {
        uint64_t hash;
        NativeHandler fn;
        const char* name;
    };
    const std::array<Entry, 6> entries{{
        {pool_get_capacity_hash, &pool_get_capacity_native, pool_get_capacity_name},
        {pool_get_count_hash, &pool_get_count_native, pool_get_count_name},
        {pool_snapshot_hash, &pool_snapshot_native, pool_snapshot_name},
        {pool_snapshot_at_hash, &pool_snapshot_at_native, pool_snapshot_at_name},
        {pool_find_nearest_hash, &pool_find_nearest_native, pool_find_nearest_name},
        {pool_count_in_radius_hash, &pool_count_in_radius_native, pool_count_in_radius_name},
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
