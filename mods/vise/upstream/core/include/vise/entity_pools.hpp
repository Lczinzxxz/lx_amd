#ifndef VISE_ENTITY_POOLS_HPP
#define VISE_ENTITY_POOLS_HPP

// Guarded RAGE9 entity pool introspection & nearby entity enumeration for
// VI 1.0.2.1 (peds, vehicles, objects).
//
// Verified against game_scarlett_master.exe 1.0.2.1 (see
// plugins/vise-menu/src/scarlett_runtime.cpp and
// docs/re-deep/{entity-lifecycle,world-time-density,vehicles-driving-traffic,
// wardrobe-ped-models,randomizer-model-swaps}-1.0.2.1.md):
//
//   - Ped pool pointer global     : RVA 0x0ABB6918 (stride 0x100, [ent+0x30] == 3)
//   - Vehicle pool pointer global : RVA 0x0ABBE8C8 (stride 0x100, [ent+0x30] == 2)
//   - Object pool pointer global  : RVA 0x0ABBE2E8 (stride 0x110, [ent+0x30] == 4)
//   - Entity -> 16B scrGuid       : RVA 0x002A6520 (void(void* ent, EntityPoolHandle* out, int mode=2))
//   - 16B scrGuid -> Entity*      : RVA 0x004372D0 (uintptr_t(const EntityPoolHandle* guid))
//
// Each pool header (0x38 bytes) uses RAGE9's fwPool layout:
//   +0x00 storage, +0x08 stride, +0x0C capacity, +0x10 used,
//   +0x20 free_head, +0x28 slots (uint32_t[capacity]), +0x30 mask (0x0001FFFF).
// A slot i is occupied iff (slots[i] & mask) == mask (equivalently (~slots[i] & mask) == 0).
// Packed world position at entity +0x70 (local f32 x, y, z) and +0x7C (u32 sector:
// low int16 = sector_x, high int16 = sector_y; world = local + 32.0f * sector).
//
// Registered VISE::_* built-in natives:
//   VISE::_POOL_GET_CAPACITY    (i32->i32)
//   VISE::_POOL_GET_COUNT       (i32->i32)
//   VISE::_POOL_SNAPSHOT        (i32->i32)
//   VISE::_POOL_SNAPSHOT_AT     (i32,i32->h)
//   VISE::_POOL_FIND_NEAREST    (i32,f32,f32,f32,f32,h->h)
//   VISE::_POOL_COUNT_IN_RADIUS (i32,f32,f32,f32,f32->i32)

#include <vise/fault_guard.hpp>
#include <vise/game_call.hpp>
#include <vise/native_registry.hpp>

#include <atomic>
#include <cstddef>
#include <cstdint>

namespace vise::core {

// Minimum PE image size covering stock 1.0.2.1 (0x0B06D000) and native builds (>= 0x0B06D000).
inline constexpr uint32_t entity_pool_min_image_size = 0x0B06D000u;

// Verified 1.0.2.1 RVAs.
inline constexpr uintptr_t entity_pool_ped_ptr_rva = 0x0ABB6918u;
inline constexpr uintptr_t entity_pool_vehicle_ptr_rva = 0x0ABBE8C8u;
inline constexpr uintptr_t entity_pool_object_ptr_rva = 0x0ABBE2E8u;
inline constexpr uintptr_t entity_to_guid_rva = 0x002A6520u;
inline constexpr uintptr_t entity_guid_lookup_rva = 0x004372D0u;

// Verified 1.0.2.1 entity slot field offsets.
inline constexpr std::size_t entity_vtable_offset = 0x00u;
inline constexpr std::size_t entity_archetype_offset = 0x20u;
inline constexpr std::size_t entity_type_offset = 0x30u;
inline constexpr std::size_t entity_packed_pos_offset = 0x70u;
inline constexpr std::size_t entity_packed_sector_offset = 0x7Cu;
inline constexpr std::size_t entity_header_probe_bytes = 0x80u;

inline constexpr uint8_t entity_type_vehicle = 2u;
inline constexpr uint8_t entity_type_ped = 3u;
inline constexpr uint8_t entity_type_object = 4u;

inline constexpr float entity_pool_sector_size = 32.0f;
inline constexpr uint32_t entity_pool_index_mask = 0x0001FFFFu;
inline constexpr uint32_t entity_pool_gen_mask = 0x07FE0000u;
inline constexpr uint32_t entity_pool_handle_gen_mask = 0xFFFE0000u;

inline constexpr uint32_t entity_pool_max_ped_capacity = 16384u;
inline constexpr uint32_t entity_pool_max_vehicle_capacity = 16384u;
inline constexpr uint32_t entity_pool_max_object_capacity = 65536u;
inline constexpr std::size_t entity_pool_max_snapshot = 16384u;

// Public VISE::_* native names and 64-bit hashes.
inline constexpr uint64_t pool_get_capacity_hash = 0x56495345504C4350ull; // "VISEPLCP"
inline constexpr const char* pool_get_capacity_name = "VISE::_POOL_GET_CAPACITY";

inline constexpr uint64_t pool_get_count_hash = 0x56495345504C4354ull; // "VISEPLCT"
inline constexpr const char* pool_get_count_name = "VISE::_POOL_GET_COUNT";

inline constexpr uint64_t pool_snapshot_hash = 0x56495345504C534Eull; // "VISEPLSN"
inline constexpr const char* pool_snapshot_name = "VISE::_POOL_SNAPSHOT";

inline constexpr uint64_t pool_snapshot_at_hash = 0x56495345504C5341ull; // "VISEPLSA"
inline constexpr const char* pool_snapshot_at_name = "VISE::_POOL_SNAPSHOT_AT";

inline constexpr uint64_t pool_find_nearest_hash = 0x56495345504C464Eull; // "VISEPLFN"
inline constexpr const char* pool_find_nearest_name = "VISE::_POOL_FIND_NEAREST";

inline constexpr uint64_t pool_count_in_radius_hash = 0x56495345504C4352ull; // "VISEPLCR"
inline constexpr const char* pool_count_in_radius_name = "VISE::_POOL_COUNT_IN_RADIUS";

enum class EntityPoolKind : int32_t {
    ped = 0,
    vehicle = 1,
    object = 2,
};

struct RawEntityPoolHeader {
    uintptr_t storage = 0u;   // +0x00: base of contiguous entity slot array
    uint32_t stride = 0u;     // +0x08: byte stride per slot (0x100 ped/veh, 0x110 obj)
    uint32_t capacity = 0u;   // +0x0C: maximum number of slots
    uint32_t used = 0u;       // +0x10: active slot counter maintained by pool
    uint32_t reserved = 0u;   // +0x14
    uintptr_t pages = 0u;     // +0x18
    uint64_t free_head = 0u;  // +0x20: intrusive freelist head
    uintptr_t slots = 0u;     // +0x28: uint32_t[capacity] slot state/generation words
    uint32_t mask = 0u;       // +0x30: occupied bitmask (0x0001FFFF)
    uint32_t padding = 0u;    // +0x34
};
static_assert(sizeof(RawEntityPoolHeader) == 0x38u);
static_assert(offsetof(RawEntityPoolHeader, stride) == 0x08u);
static_assert(offsetof(RawEntityPoolHeader, capacity) == 0x0Cu);
static_assert(offsetof(RawEntityPoolHeader, used) == 0x10u);
static_assert(offsetof(RawEntityPoolHeader, slots) == 0x28u);
static_assert(offsetof(RawEntityPoolHeader, mask) == 0x30u);

struct alignas(16) EntityPoolHandle {
    uint64_t lo = 0u;
    uint64_t hi = 0u;

    constexpr bool valid() const noexcept { return lo != 0u || hi != 0u; }
    constexpr bool operator==(const EntityPoolHandle&) const noexcept = default;
};
static_assert(sizeof(EntityPoolHandle) == 16u);

struct EntityPoolVec3 {
    float x = 0.0f;
    float y = 0.0f;
    float z = 0.0f;
};

using EntityPoolMemoryReadFn = bool (*)(uintptr_t addr, void* dst, std::size_t size) noexcept;
using EntityPoolExecCheckFn = bool (*)(uintptr_t addr) noexcept;

struct EntityPoolsGame {
    uint64_t image_base = 0u;
    uint32_t image_size = 0u;
    uintptr_t ped_pool_ptr_addr = 0u;
    uintptr_t vehicle_pool_ptr_addr = 0u;
    uintptr_t object_pool_ptr_addr = 0u;
    void (VISE_GAME_CALL *entity_to_guid)(void* entity, EntityPoolHandle* out, int mode) = nullptr;
    uintptr_t (VISE_GAME_CALL *resolve_guid)(const EntityPoolHandle* guid) = nullptr;
};

struct EntityPoolsNative {
    EntityPoolsGame game{};
    bool (*thread_ready)() noexcept = nullptr;
    EntityPoolMemoryReadFn read_bytes = nullptr;
    EntityPoolExecCheckFn is_exec = nullptr;
    void (*on_fault)(const char* stage, const void* target,
                     const FaultReport& report) noexcept = nullptr;
    std::size_t max_snapshot_entries = entity_pool_max_snapshot;
    std::atomic<bool> disabled{false};
};

// Resolves 1.0.2.1 pool pointer addresses and entity GUID helpers from `image_base` / `image_size`.
// Supports both stock 1.0.2.1 (0x0B06D000) and native builds with extended image_size (>= 0x0B06D000).
[[nodiscard]] bool resolve_entity_pools(uint64_t image_base,
                                        uint32_t image_size,
                                        EntityPoolsGame& out) noexcept;

// Default fault-guarded memory reader (VirtualQuery + invoke_guarded memcpy).
[[nodiscard]] bool default_entity_pool_read(uintptr_t addr, void* dst, std::size_t size) noexcept;

// RAGE9 fwPool slot & handle predicates.
[[nodiscard]] bool pool_slot_is_occupied(uint32_t slot_state, uint32_t mask) noexcept;
[[nodiscard]] uint32_t encode_pool_handle(uint32_t slot_index, uint32_t slot_state) noexcept;
[[nodiscard]] bool pool_handle_matches_slot(uint32_t pool_handle,
                                            uint32_t capacity,
                                            uint32_t slot_state,
                                            uint32_t mask) noexcept;
[[nodiscard]] bool entity_guid_is_sane(EntityPoolHandle handle) noexcept;

// Decodes packed world coordinates from the first 0x80 bytes of a CEntity slot (+0x70/+0x7C).
[[nodiscard]] bool decode_entity_packed_coords(const uint8_t* entity_bytes,
                                               std::size_t len,
                                               EntityPoolVec3& out) noexcept;

// Reads and sanity-checks the live fwPool header for `kind`.
[[nodiscard]] bool read_entity_pool_header(const EntityPoolsNative& state,
                                           EntityPoolKind kind,
                                           RawEntityPoolHeader& out) noexcept;

// Clears any thread-local pool snapshots captured on the calling thread.
void clear_thread_entity_pool_snapshots() noexcept;

// Registers all 6 VISE::_POOL_* natives into `registry`.
[[nodiscard]] vise_status_t register_entity_pool_natives(NativeRegistry& registry,
                                                         EntityPoolsNative& state);

} // namespace vise::core

#endif // VISE_ENTITY_POOLS_HPP
