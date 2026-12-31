#ifndef VISE_VEHICLE_PART_PARAMS_HPP
#define VISE_VEHICLE_PART_PARAMS_HPP

// Typed vehicle part parameter read/write/reset & runtime part/parameter
// introspection for VI 1.0.2.1 (#452).
//
// Verified against game_scarlett_master.exe 1.0.2.1 (see
// docs/re-deep/vehicle-part-params-1.0.2.1.md):
//   - VEHICLE::_SET_VEHICLE_PART_PARAMETER    (0x610E49FFC0081A6C, h,u32,u32,u64->b)
//   - VEHICLE::_GET_VEHICLE_PART_PARAMETER    (0x3A3276E85EA2736E, h,i32,u32->u64)
//   - VEHICLE::_SET_VEHICLE_PARAMETER_TO_DEFAULT (0xD525D75318B2353C, h,u32,u32->b)
//
// Because _SET_VEHICLE_PART_PARAMETER runs RAGE's script-heap dirty-page guard
// on its boxed value pointer (4th arg), typed setters obtain a game-allocated
// script-heap box via _GET_VEHICLE_PART_PARAMETER, validate its parameter tag,
// update the payload at +0x08 under fault guards, and pass the box back to
// _SET_VEHICLE_PART_PARAMETER on the same tick.

#include <vise/fault_guard.hpp>
#include <vise/game_call.hpp>
#include <vise/native_registry.hpp>

#include <atomic>
#include <cstddef>
#include <cstdint>
#include <vector>

namespace vise::core {

// Verified 1.0.2.1 game native hashes.
inline constexpr uint64_t vehicle_part_param_set_hash = 0x610E49FFC0081A6Cull;
inline constexpr uint64_t vehicle_part_param_get_hash = 0x3A3276E85EA2736Eull;
inline constexpr uint64_t vehicle_part_param_default_hash = 0xD525D75318B2353Cull;

// Verified 1.0.2.1 RVAs and struct offsets.
inline constexpr uintptr_t vehicle_part_resolve_rva = 0x00D35050u;
inline constexpr uintptr_t vehicle_part_get_archetype_rva = 0x050495C0u;
inline constexpr uintptr_t vehicle_param_map_buckets_rva = 0x0A020CD8u;
inline constexpr uintptr_t vehicle_param_map_count_rva = 0x0A020CE0u;
inline constexpr uintptr_t vehicle_part_type_bool_rva = 0x0ABC45B8u;
inline constexpr uintptr_t vehicle_part_type_f32_rva = 0x0ABC44A8u;
inline constexpr uintptr_t vehicle_part_type_int_rva = 0x0ABC4288u;

inline constexpr std::size_t vehicle_archetype_part_count_offset = 0x14Cu;
inline constexpr std::size_t vehicle_archetype_part_array_offset = 0x150u;
inline constexpr std::size_t vehicle_archetype_part_stride = 0x20u;

inline constexpr std::size_t vehicle_param_node_key_offset = 0x00u;
inline constexpr std::size_t vehicle_param_node_descriptor_offset = 0x08u;
inline constexpr std::size_t vehicle_param_descriptor_tag_offset = 0x04u;
inline constexpr std::size_t vehicle_param_node_next_offset = 0x30u;
inline constexpr std::size_t vehicle_part_box_payload_offset = 0x08u;

// Public VISE::_* native names and hashes.
inline constexpr uint64_t get_vehicle_part_param_f32_hash = 0x5649534556504746ull; // "VISEVPGF"
inline constexpr const char* get_vehicle_part_param_f32_name = "VISE::_GET_VEHICLE_PART_PARAM_F32";
inline constexpr uint64_t set_vehicle_part_param_f32_hash = 0x5649534556505346ull; // "VISEVPSF"
inline constexpr const char* set_vehicle_part_param_f32_name = "VISE::_SET_VEHICLE_PART_PARAM_F32";

inline constexpr uint64_t get_vehicle_part_param_i32_hash = 0x5649534556504749ull; // "VISEVPGI"
inline constexpr const char* get_vehicle_part_param_i32_name = "VISE::_GET_VEHICLE_PART_PARAM_I32";
inline constexpr uint64_t set_vehicle_part_param_i32_hash = 0x5649534556505349ull; // "VISEVPSI"
inline constexpr const char* set_vehicle_part_param_i32_name = "VISE::_SET_VEHICLE_PART_PARAM_I32";

inline constexpr uint64_t get_vehicle_part_param_bool_hash = 0x5649534556504742ull; // "VISEVPGB"
inline constexpr const char* get_vehicle_part_param_bool_name = "VISE::_GET_VEHICLE_PART_PARAM_BOOL";
inline constexpr uint64_t set_vehicle_part_param_bool_hash = 0x5649534556505342ull; // "VISEVPSB"
inline constexpr const char* set_vehicle_part_param_bool_name = "VISE::_SET_VEHICLE_PART_PARAM_BOOL";

inline constexpr uint64_t reset_vehicle_part_param_hash = 0x5649534556505254ull; // "VISEVPRT"
inline constexpr const char* reset_vehicle_part_param_name = "VISE::_RESET_VEHICLE_PART_PARAM";

inline constexpr uint64_t get_vehicle_part_count_hash = 0x5649534556505043ull; // "VISEVPPC"
inline constexpr const char* get_vehicle_part_count_name = "VISE::_GET_VEHICLE_PART_COUNT";
inline constexpr uint64_t get_vehicle_part_id_at_hash = 0x5649534556505049ull; // "VISEVPPI"
inline constexpr const char* get_vehicle_part_id_at_name = "VISE::_GET_VEHICLE_PART_ID_AT";

inline constexpr uint64_t get_vehicle_param_count_hash = 0x5649534556504D43ull; // "VISEVPMC"
inline constexpr const char* get_vehicle_param_count_name = "VISE::_GET_VEHICLE_PARAM_COUNT";
inline constexpr uint64_t get_vehicle_param_at_hash = 0x5649534556504D49ull; // "VISEVPMI"
inline constexpr const char* get_vehicle_param_at_name = "VISE::_GET_VEHICLE_PARAM_AT";

enum class VehiclePartParamTag : int32_t {
    unknown = 0,
    boolean = 1,
    f32 = 2,
    u32 = 3,
    i32 = 4,
};

struct VehicleParamEntry {
    uint32_t param_hash = 0u;
    VehiclePartParamTag tag = VehiclePartParamTag::unknown;
};

using VehiclePartMemoryReadFn = bool (*)(uintptr_t addr, void* dst, std::size_t size) noexcept;
using VehiclePartMemoryWriteFn = bool (*)(uintptr_t addr, const void* src, std::size_t size) noexcept;

struct VehiclePartParamsNative {
    NativeRegistry* natives = nullptr;
    bool (*thread_ready)() noexcept = nullptr;
    uintptr_t (VISE_GAME_CALL *resolve_vehicle)(const uint64_t* scr_guid_16b) = nullptr;
    uintptr_t (VISE_GAME_CALL *get_archetype)(uintptr_t vehicle_ptr) = nullptr;
    uintptr_t param_map_buckets_addr = 0u;
    uintptr_t param_map_count_addr = 0u;
    uintptr_t type_obj_bool_addr = 0u;
    uintptr_t type_obj_f32_addr = 0u;
    uintptr_t type_obj_int_addr = 0u;
    VehiclePartMemoryReadFn read_bytes = nullptr;
    VehiclePartMemoryWriteFn write_bytes = nullptr;
    void (*on_fault)(const char* stage, const void* target, const FaultReport& report) noexcept = nullptr;
    std::atomic<bool> disabled{false};
};

// Decodes the 4-bit signed value tag stored in descriptor+0x04
// (matching 1.0.2.1's `shl eax, 28; sar eax, 28` unpack in 0x05AD7540 / 0x02B7B1E0).
[[nodiscard]] VehiclePartParamTag decode_vehicle_part_param_tag(uint32_t descriptor_word) noexcept;

// Checks the verified 12-byte prologue of 1.0.2.1 CVehicle* handle resolver 0x00D35050.
[[nodiscard]] bool vehicle_resolve_prologue_matches(const uint8_t* code, std::size_t len) noexcept;

// Looks up `param_hash` in the runtime hash map (buckets_addr / count_addr).
[[nodiscard]] bool lookup_vehicle_param_tag(uintptr_t buckets_addr,
                                            uintptr_t count_addr,
                                            uint32_t param_hash,
                                            VehiclePartMemoryReadFn read_fn,
                                            VehiclePartParamTag& out_tag) noexcept;

// Enumerates all valid entries in the runtime parameter hash map in bucket order.
[[nodiscard]] bool enumerate_vehicle_params(uintptr_t buckets_addr,
                                            uintptr_t count_addr,
                                            VehiclePartMemoryReadFn read_fn,
                                            std::vector<VehicleParamEntry>& out,
                                            std::size_t max_entries = 8192u);

// Enumerates all part_id hashes from a vehicle archetype's part table (+0x14C / +0x150).
[[nodiscard]] bool enumerate_vehicle_archetype_parts(uintptr_t archetype_addr,
                                                     VehiclePartMemoryReadFn read_fn,
                                                     std::vector<uint32_t>& out,
                                                     std::size_t max_entries = 4096u);

// Default fault-guarded process memory readers/writers (VirtualQuery + SEH on Windows).
[[nodiscard]] bool default_vehicle_part_read(uintptr_t addr, void* dst, std::size_t size) noexcept;
[[nodiscard]] bool default_vehicle_part_write(uintptr_t addr, const void* src, std::size_t size) noexcept;

// Registers all 11 VISE::_* vehicle part parameter natives into `registry`.
[[nodiscard]] vise_status_t register_vehicle_part_param_natives(NativeRegistry& registry,
                                                                VehiclePartParamsNative& state);

} // namespace vise::core

#endif // VISE_VEHICLE_PART_PARAMS_HPP
