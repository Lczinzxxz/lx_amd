#ifndef VISE_DOOR_NATIVES_HPP
#define VISE_DOOR_NATIVES_HPP

// Guarded RAGE9 Swiss-table World Doors introspection & nearest lookup for
// VI 1.0.2.1 (OBJECT:: door registry, not vehicle doors).
//
// Verified against game_scarlett_master.exe 1.0.2.1 (see
// docs/re-deep/world-doors-1.0.2.1.md):
//
//   - Door registry header : RVA 0x07C22880 (u32 group_count, u32 door_count, uintptr_t groups)
//   - Registry lock word   : RVA 0x07C22980 (not taken; lockless guarded memory reads)
//   - Swiss-table group    : 0x110 bytes = 16 control bytes + 16 slots of { u64 id, uintptr_t record }
//     Occupied iff (ctrl & 0x80) == 0 && ctrl == (id & 0x7F). High bit set = empty or deleted.
//   - Door record fields   :
//       +0x00 ptr vtable
//       +0x10 u64 door_id (matches table slot id)
//       +0x22 u8  state flags (bit 2 = registered)
//       +0x2C u32 object_handle (0x1FFFF = no object streamed in; resolves via g_ObjectPool)
//       +0x30 u32 door_kind
//       +0x34 u32 flags (bit 0 = locked, (flags & 0x280000) == 0x80000 = broken, 0x01000001 = hard locked)
//       +0xE4 u16 open_ratio fallback (IEEE binary16; _GET_DOOR_OPEN_RATIO)
//       +0xEA u16 open_ratio primary  (IEEE binary16; getters/setters)
//       +0xEE u16 target_ratio        (IEEE binary16)
//   - Object pool pointer  : RVA 0x0ABBE2E8 (shared with entity_pools.hpp; packed coords +0x70/+0x7C)
//
// Registered VISE::_* built-in natives:
//   VISE::_DOOR_GET_COUNT    (->i32)
//   VISE::_DOOR_SNAPSHOT     (->i32)
//   VISE::_DOOR_SNAPSHOT_AT  (i32->u64)
//   VISE::_DOOR_GET_INFO     (u64->b,u32,f32,f32)
//   VISE::_DOOR_GET_POS      (u64->b,v3)
//   VISE::_DOOR_FIND_NEAREST (f32,f32,f32,f32->u64)

#include <vise/entity_pools.hpp>
#include <vise/fault_guard.hpp>
#include <vise/native_registry.hpp>

#include <atomic>
#include <cstddef>
#include <cstdint>

namespace vise::core {

// Minimum PE image size covering stock 1.0.2.1 (0x0B06D000) and native builds (>= 0x0B06D000).
inline constexpr uint32_t door_natives_min_image_size = entity_pool_min_image_size;

// Verified 1.0.2.1 RVAs.
inline constexpr uintptr_t door_table_rva = 0x07C22880u;
inline constexpr uintptr_t door_table_lock_rva = 0x07C22980u;

// Swiss-table geometry & safety caps.
inline constexpr std::size_t door_table_group_slots = 16u;
inline constexpr uint32_t door_table_max_groups = 16384u;
inline constexpr std::size_t door_max_snapshot = 16384u;

// Verified 1.0.2.1 door record field offsets.
inline constexpr std::size_t door_record_vtable_offset = 0x00u;
inline constexpr std::size_t door_record_id_offset = 0x10u;
inline constexpr std::size_t door_record_state_offset = 0x22u;
inline constexpr std::size_t door_record_object_handle_offset = 0x2Cu;
inline constexpr std::size_t door_record_kind_offset = 0x30u;
inline constexpr std::size_t door_record_flags_offset = 0x34u;
inline constexpr std::size_t door_record_open_ratio_e4_offset = 0xE4u;
inline constexpr std::size_t door_record_open_ratio_ea_offset = 0xEAu;
inline constexpr std::size_t door_record_target_ratio_ee_offset = 0xEEu;
inline constexpr std::size_t door_record_probe_bytes = 0xF0u;

// Sentinel handle & verified flag bits.
inline constexpr uint32_t door_unstreamed_object_handle = 0x0001FFFFu;
inline constexpr uint32_t door_flag_locked = 0x00000001u;
inline constexpr uint32_t door_flag_broken_mask = 0x00280000u;
inline constexpr uint32_t door_flag_broken_value = 0x00080000u;
inline constexpr uint32_t door_flags_permanently_locked = 0x01000001u;

// Public VISE::_* native names and 64-bit hashes.
inline constexpr uint64_t door_get_count_hash = 0x5649534544524354ull; // "VISEDRCT"
inline constexpr const char* door_get_count_name = "VISE::_DOOR_GET_COUNT";

inline constexpr uint64_t door_snapshot_hash = 0x564953454452534Eull; // "VISEDRSN"
inline constexpr const char* door_snapshot_name = "VISE::_DOOR_SNAPSHOT";

inline constexpr uint64_t door_snapshot_at_hash = 0x5649534544525341ull; // "VISEDRSA"
inline constexpr const char* door_snapshot_at_name = "VISE::_DOOR_SNAPSHOT_AT";

inline constexpr uint64_t door_get_info_hash = 0x564953454452494Eull; // "VISEDRIN"
inline constexpr const char* door_get_info_name = "VISE::_DOOR_GET_INFO";

inline constexpr uint64_t door_get_pos_hash = 0x5649534544525053ull; // "VISEDRPS"
inline constexpr const char* door_get_pos_name = "VISE::_DOOR_GET_POS";

inline constexpr uint64_t door_find_nearest_hash = 0x564953454452464Eull; // "VISEDRFN"
inline constexpr const char* door_find_nearest_name = "VISE::_DOOR_FIND_NEAREST";

struct RawDoorTableHeader {
    uint32_t group_count = 0u; // +0x00: power-of-two Swiss-table group count (128 live)
    uint32_t door_count = 0u;  // +0x04: active door count (1,250 live)
    uintptr_t groups = 0u;     // +0x08: pointer to RawDoorTableGroup[group_count]
};
static_assert(sizeof(RawDoorTableHeader) == 0x10u);
static_assert(offsetof(RawDoorTableHeader, group_count) == 0x00u);
static_assert(offsetof(RawDoorTableHeader, door_count) == 0x04u);
static_assert(offsetof(RawDoorTableHeader, groups) == 0x08u);

struct RawDoorTableSlot {
    uint64_t id = 0u;           // +0x00: 64-bit door id
    uintptr_t record_ptr = 0u;  // +0x08: pointer to door record
};
static_assert(sizeof(RawDoorTableSlot) == 0x10u);

struct RawDoorTableGroup {
    uint8_t ctrl[door_table_group_slots]{};          // +0x00: 16 Swiss-table control bytes
    RawDoorTableSlot slots[door_table_group_slots]{}; // +0x10: 16 (id, record_ptr) pairs
};
static_assert(sizeof(RawDoorTableGroup) == 0x110u);
static_assert(offsetof(RawDoorTableGroup, ctrl) == 0x00u);
static_assert(offsetof(RawDoorTableGroup, slots) == 0x10u);

struct DoorInfo {
    uint32_t flags = 0u;
    float open_ratio = 0.0f;
    float target_ratio = 0.0f;
};

struct DoorNativesGame {
    uint64_t image_base = 0u;
    uint32_t image_size = 0u;
    uintptr_t door_table_addr = 0u;
    uintptr_t object_pool_ptr_addr = 0u;
};

struct DoorNativesState {
    DoorNativesGame game{};
    bool (*thread_ready)() noexcept = nullptr;
    EntityPoolMemoryReadFn read_bytes = nullptr;
    EntityPoolExecCheckFn is_exec = nullptr;
    void (*on_fault)(const char* stage, const void* target,
                     const FaultReport& report) noexcept = nullptr;
    std::size_t max_snapshot_entries = door_max_snapshot;
    std::atomic<bool> disabled{false};
};

// Resolves 1.0.2.1 door registry and object pool pointer addresses from `image_base` / `image_size`.
// Supports stock 1.0.2.1 (0x0B06D000) and native builds with extended image_size (>= 0x0B06D000).
[[nodiscard]] bool resolve_door_natives(uint64_t image_base,
                                        uint32_t image_size,
                                        DoorNativesGame& out) noexcept;

// IEEE 754 binary16 (half-float) decoders.
// `decode_half_float_checked` returns false (and writes 0.0f) for NaN / Inf, and true for all
// finite values including +-0, normals, and subnormals.
// `decode_half_float` returns 0.0f for NaN / Inf.
[[nodiscard]] bool decode_half_float_checked(uint16_t bits, float& out) noexcept;
[[nodiscard]] float decode_half_float(uint16_t bits) noexcept;

// Returns true iff `ctrl` marks an occupied Swiss-table slot matching `door_id`.
[[nodiscard]] bool door_ctrl_matches_id(uint8_t ctrl, uint64_t door_id) noexcept;

// Parses flags, open_ratio (+0xEA with +0xE4 fallback), and target_ratio (+0xEE) from raw record bytes.
[[nodiscard]] bool parse_door_record_info(const uint8_t* record_bytes,
                                          std::size_t len,
                                          DoorInfo& out) noexcept;

// Reads and sanity-checks the live door Swiss-table header.
[[nodiscard]] bool read_door_table_header(const DoorNativesState& state,
                                          RawDoorTableHeader& out) noexcept;

// Clears any thread-local door ID snapshot captured on the calling thread.
void clear_thread_door_snapshot() noexcept;

// Registers all 6 VISE::_DOOR_* natives into `registry`.
[[nodiscard]] vise_status_t register_door_natives(NativeRegistry& registry,
                                                  DoorNativesState& state);

} // namespace vise::core

#endif // VISE_DOOR_NATIVES_HPP
