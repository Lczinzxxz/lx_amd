#ifndef VISE_VEHICLE_HANDLING_NATIVES_HPP
#define VISE_VEHICLE_HANDLING_NATIVES_HPP

// Core VISE::_* built-in natives for live per-vehicle handling/physics tuning
// and read-only vehicle mod-kit catalog introspection on VI 1.0.2.1.
//
// Every RVA and struct offset below is verified against game_scarlett_master.exe
// build 1.0.2.1 (ImageBase=0x140000000, SizeOfImage>=0x0B06D000,
// TimeDateStamp=0x6AF783D4):
//   - CVehicle* handle resolver:     0x00D35050 (docs/architecture/gta6-scarlett-ecs-reference.md)
//   - CVehicleECS lookup tables:     0x0ABBDFE4 (components_per_entity),
//                                    0x0ABBDFF0 (uint16_t* index_table),
//                                    0x0ABBE000 (ComponentPoolSpan* pools)
//   - CVehicleECS_C01 (0x01):        +0x284 fDeformationScale, +0x448 fGravity,
//                                    +0x460 fTopSpeedModifierPct ([-99, +100])
//   - CVehicleECS_C0C (0x0C):        +0xB8 fCheatPowerIncrease (+0xD9 u8 active)
//   - CVehicleECS_C10 (0x10):        +0x18 CHandlingData* (+0x9C fInitialDriveMaxFlatVel),
//                                    +0x8C fMaxSpeedScale
//   - CVehicleECS_C11 (0x11):        +0xCD0/+0xCD4/+0xCD8 fCustomSpeedMult0..2
//                                    (+0x3078 bit 1 active)
//   - CVehicleECS_C12 (0x12):        +0xA4 fNitrousLevel, +0xA8 fNitrousCapacity
//   - CVehicleECS_C16 (0x16):        +0xA4 fExteriorDirtLevel, +0xAC fInteriorDirtLevel
//   - CVehicleECS_C1E (0x1E):        0x04E68150, CVehicleModComponent +0x2E0 fittedModKitHash
//   - CVehicleECS_C2E (0x2E):        +0x244 fPetrolTankHealthOverride
//   - CVehicleECS_C32 (0x32):        +0x10 flags (bit 0 native lowered), +0x94 count,
//                                    +0x98 CWheel**, +0xC8 u8[22] eHierarchyId-0x1E LUT,
//                                    get_wheel=0x0552ACC0, set_runtime_h=0x024F1DD0,
//                                    set_visual_h=0x053D5CF0
//   - Mod-kit catalog reader:        core/include/vise/vehicle_mod_shop.hpp
//                                    (g_ItemDatabaseBase=0x0AB83EC0, g_ModKitCatalog=0x0A922F20)

#include <vise/fault_guard.hpp>
#include <vise/game_call.hpp>
#include <vise/native_registry.hpp>
#include <vise/vehicle_mod_shop.hpp>

#include <atomic>
#include <cstddef>
#include <cstdint>
#include <mutex>
#include <span>
#include <unordered_map>
#include <vector>

namespace vise::core {

// Verified 1.0.2.1 RVAs.
inline constexpr uintptr_t vehicle_handling_resolve_rva = 0x00D35050u;
inline constexpr uintptr_t vehicle_ecs_c1e_getter_rva = 0x04E68150u;
inline constexpr uintptr_t vehicle_ecs_wheel_get_rva = 0x0552ACC0u;
inline constexpr uintptr_t vehicle_wheel_height_set_rva = 0x024F1DD0u;
inline constexpr uintptr_t vehicle_wheel_visual_height_set_rva = 0x053D5CF0u;

inline constexpr uintptr_t vehicle_ecs_components_per_entity_rva = 0x0ABBDFE4u;
inline constexpr uintptr_t vehicle_ecs_index_table_rva = 0x0ABBDFF0u;
inline constexpr uintptr_t vehicle_ecs_pools_rva = 0x0ABBE000u;

// Verified 1.0.2.1 CVehicle & CVehicleECS layout constants.
inline constexpr uint32_t vehicle_ecs_domain_mask = 0x003E0000u;
inline constexpr uint32_t vehicle_ecs_domain_tag = 0x00040000u;
inline constexpr uint32_t vehicle_ecs_slot_mask = 0x0001FFFFu;
inline constexpr uint16_t vehicle_ecs_absent_index = 0xFFFFu;

inline constexpr std::size_t vehicle_entity_type_offset = 0x30u;
inline constexpr uint8_t vehicle_entity_type_expected = 2u;
inline constexpr std::size_t vehicle_ecs_handle_offset = 0x9Cu;

inline constexpr uint8_t vehicle_ecs_comp_c01 = 0x01u;
inline constexpr uint8_t vehicle_ecs_comp_c0c = 0x0Cu;
inline constexpr uint8_t vehicle_ecs_comp_c10 = 0x10u;
inline constexpr uint8_t vehicle_ecs_comp_c11 = 0x11u;
inline constexpr uint8_t vehicle_ecs_comp_c12 = 0x12u;
inline constexpr uint8_t vehicle_ecs_comp_c16 = 0x16u;
inline constexpr uint8_t vehicle_ecs_comp_c1e = 0x1Eu;
inline constexpr uint8_t vehicle_ecs_comp_c2e = 0x2Eu;
inline constexpr uint8_t vehicle_ecs_comp_c32 = 0x32u;

// Verified 1.0.2.1 component offsets.
inline constexpr std::size_t vehicle_c01_deform_scale_offset = 0x284u;
inline constexpr std::size_t vehicle_c01_gravity_offset = 0x448u;
inline constexpr std::size_t vehicle_c01_top_speed_pct_offset = 0x460u;

inline constexpr std::size_t vehicle_c0c_cheat_power_offset = 0xB8u;
inline constexpr std::size_t vehicle_c0c_cheat_power_active_offset = 0xD9u;

inline constexpr std::size_t vehicle_c10_handling_data_offset = 0x18u;
inline constexpr std::size_t vehicle_c10_max_speed_scale_offset = 0x8Cu;
inline constexpr std::size_t vehicle_handling_max_flat_vel_offset = 0x9Cu;

inline constexpr std::size_t vehicle_c11_custom_speed_mult0_offset = 0xCD0u;
inline constexpr std::size_t vehicle_c11_custom_speed_mult1_offset = 0xCD4u;
inline constexpr std::size_t vehicle_c11_custom_speed_mult2_offset = 0xCD8u;
inline constexpr std::size_t vehicle_c11_custom_speed_flags_offset = 0x3078u;
inline constexpr uint8_t vehicle_c11_custom_speed_enable_bit = 0x02u;

inline constexpr std::size_t vehicle_c12_nitrous_level_offset = 0xA4u;
inline constexpr std::size_t vehicle_c12_nitrous_capacity_offset = 0xA8u;

inline constexpr std::size_t vehicle_c16_exterior_dirt_offset = 0xA4u;
inline constexpr std::size_t vehicle_c16_interior_dirt_offset = 0xACu;

inline constexpr std::size_t vehicle_c2e_petrol_health_override_offset = 0x244u;

inline constexpr std::size_t vehicle_c32_flags_offset = 0x10u;
inline constexpr std::size_t vehicle_c32_wheel_count_offset = 0x94u;
inline constexpr std::size_t vehicle_c32_wheels_ptr_offset = 0x98u;
inline constexpr std::size_t vehicle_c32_hierarchy_lut_offset = 0xC8u;
inline constexpr uint32_t vehicle_c32_hierarchy_base = 0x1Eu;
inline constexpr uint32_t vehicle_c32_hierarchy_count = 22u;

inline constexpr std::size_t vehicle_wheel_visual_offset = 0xC00u;
inline constexpr std::size_t vehicle_wheel_owner_offset = 0x1160u;
inline constexpr std::size_t vehicle_wheel_runtime_offset = 0x1180u;
inline constexpr std::size_t vehicle_wheel_runtime_info_offset = 0x08u;
inline constexpr std::size_t vehicle_wheel_runtime_height_offset = 0x48u;
inline constexpr std::size_t vehicle_wheel_runtime_secondary_offset = 0x4Cu;
inline constexpr std::size_t vehicle_wheel_info_authored_offset = 0x9Cu;

// Verified 1.0.2.1 game native hash used when updating cheat power multiplier.
inline constexpr uint64_t vehicle_set_cheat_power_increase_hash = 0xAD41E5E73182066Bull;

// Public VISE::_* native hashes and names.
inline constexpr uint64_t get_vehicle_handling_f32_hash = 0x5649534556484746ull; // "VISEVHGF"
inline constexpr const char* get_vehicle_handling_f32_name = "VISE::_GET_VEHICLE_HANDLING_F32";

inline constexpr uint64_t set_vehicle_handling_f32_hash = 0x5649534556485346ull; // "VISEVHSF"
inline constexpr const char* set_vehicle_handling_f32_name = "VISE::_SET_VEHICLE_HANDLING_F32";

inline constexpr uint64_t reset_vehicle_handling_field_hash = 0x5649534556485246ull; // "VISEVHRF"
inline constexpr const char* reset_vehicle_handling_field_name = "VISE::_RESET_VEHICLE_HANDLING_FIELD";

inline constexpr uint64_t reset_vehicle_handling_hash = 0x5649534556485241ull; // "VISEVHRA"
inline constexpr const char* reset_vehicle_handling_name = "VISE::_RESET_VEHICLE_HANDLING";

inline constexpr uint64_t get_vehicle_handling_field_count_hash = 0x5649534556484643ull; // "VISEVHFC"
inline constexpr const char* get_vehicle_handling_field_count_name = "VISE::_GET_VEHICLE_HANDLING_FIELD_COUNT";

inline constexpr uint64_t get_vehicle_handling_field_at_hash = 0x5649534556484641ull; // "VISEVHFA"
inline constexpr const char* get_vehicle_handling_field_at_name = "VISE::_GET_VEHICLE_HANDLING_FIELD_AT";

inline constexpr uint64_t get_vehicle_handling_field_name_at_hash = 0x564953455648464Eull; // "VISEVHFN"
inline constexpr const char* get_vehicle_handling_field_name_at_name = "VISE::_GET_VEHICLE_HANDLING_FIELD_NAME_AT";

inline constexpr uint64_t get_vehicle_mod_kit_hash_hash = 0x56495345564D4B48ull; // "VISEVMKH"
inline constexpr const char* get_vehicle_mod_kit_hash_name = "VISE::_GET_VEHICLE_MOD_KIT_HASH";

inline constexpr uint64_t get_vehicle_mod_kit_group_count_hash = 0x56495345564D4743ull; // "VISEVMGC"
inline constexpr const char* get_vehicle_mod_kit_group_count_name = "VISE::_GET_VEHICLE_MOD_KIT_GROUP_COUNT";

inline constexpr uint64_t get_vehicle_mod_kit_item_count_hash = 0x56495345564D4943ull; // "VISEVMIC"
inline constexpr const char* get_vehicle_mod_kit_item_count_name = "VISE::_GET_VEHICLE_MOD_KIT_ITEM_COUNT";

inline constexpr uint64_t get_vehicle_mod_kit_item_hash_hash = 0x56495345564D4948ull; // "VISEVMIH"
inline constexpr const char* get_vehicle_mod_kit_item_hash_name = "VISE::_GET_VEHICLE_MOD_KIT_ITEM_HASH";

inline constexpr std::size_t kMaxTrackedHandlingVehicles = 512u;

enum class VehicleHandlingStorageKind : uint8_t {
    component_f32 = 0,
    handling_data_f32 = 1,
    cheat_power_f32 = 2,
    custom_speed_mult = 3,
    wheel_height_f32 = 4,
};

struct VehicleHandlingFieldDesc {
    const char* name = "";
    uint32_t hash_ci = 0u; // Case-insensitive JOAAT32 (canonical; matches vise.hash())
    uint32_t hash_cs = 0u; // Case-sensitive atLiteralStringHash (accepted alias)
    VehicleHandlingStorageKind kind = VehicleHandlingStorageKind::component_f32;
    uint8_t component_id = 0u;
    uint32_t field_offset = 0u; // Component/struct byte offset, or eHierarchyId for wheel heights
    float min_value = 0.0f;
    float max_value = 0.0f;
};

struct VehicleHandlingOverrideEntry {
    uint32_t field_hash = 0u;
    uintptr_t target_addr = 0u;
    uintptr_t aux_addr = 0u;
    float stock_value = 0.0f;
    uint8_t stock_aux = 0u;
    bool has_aux = false;
};

struct VehicleHandlingVehicleRecord {
    uintptr_t vehicle_ptr = 0u;
    uint64_t touch_seq = 0u;
    std::vector<VehicleHandlingOverrideEntry> fields;
};

using VehicleHandlingMemoryReadFn = bool (*)(uintptr_t addr, void* dst, std::size_t size) noexcept;
using VehicleHandlingMemoryWriteFn = bool (*)(uintptr_t addr, const void* src, std::size_t size) noexcept;

struct VehicleHandlingNativesState {
    NativeRegistry* natives = nullptr;
    bool (*thread_ready)() noexcept = nullptr;
    uintptr_t (VISE_GAME_CALL *resolve_vehicle)(const uint64_t* scr_guid_16b) = nullptr;
    uintptr_t (VISE_GAME_CALL *get_wheel)(void* c32, uint32_t hierarchy_id) = nullptr;
    void (VISE_GAME_CALL *set_wheel_runtime_height)(uintptr_t runtime, float value) = nullptr;
    void (VISE_GAME_CALL *set_wheel_visual_height)(uintptr_t wheel_visual, float value) = nullptr;

    uintptr_t ecs_components_per_entity_addr = 0u;
    uintptr_t ecs_index_table_addr = 0u;
    uintptr_t ecs_pools_addr = 0u;

    const void* image_base = nullptr;
    uint32_t image_size = 0u;
    uint32_t coff_timestamp = 0u;
    ModKitCatalogView mod_kit_view{};

    VehicleHandlingMemoryReadFn read_bytes = nullptr;
    VehicleHandlingMemoryWriteFn write_bytes = nullptr;
    ModKitReadableFn mod_kit_readable = nullptr;
    void* mod_kit_readable_user = nullptr;
    void (*on_fault)(const char* stage, const void* target, const FaultReport& report) noexcept = nullptr;

    std::atomic<bool> disabled{false};
    mutable std::mutex mutex;
    uint64_t next_seq = 1u;
    std::vector<VehicleHandlingVehicleRecord> vehicle_overrides;
    std::unordered_map<uintptr_t, float> shared_handling_stock;
    std::unordered_map<uintptr_t, uint8_t> custom_speed_aux_stock;

    void clear_overrides() noexcept;
};

// Returns the verified 1.0.2.1 handling/physics field table.
[[nodiscard]] std::span<const VehicleHandlingFieldDesc> vehicle_handling_fields() noexcept;

// Resolves a handling field by case-insensitive JOAAT32 or case-sensitive literal JOAAT32.
[[nodiscard]] const VehicleHandlingFieldDesc* find_vehicle_handling_field(uint32_t field_hash) noexcept;

// Prologue checks for build 1.0.2.1 verification before offering live natives.
[[nodiscard]] bool vehicle_handling_resolve_prologue_matches(const uint8_t* code, std::size_t len) noexcept;
[[nodiscard]] bool vehicle_ecs_c1e_prologue_matches(const uint8_t* code, std::size_t len) noexcept;
[[nodiscard]] bool vehicle_wheel_height_prologues_match(const uint8_t* get_wheel_code,
                                                        std::size_t get_wheel_len,
                                                        const uint8_t* set_height_code,
                                                        std::size_t set_height_len,
                                                        const uint8_t* set_visual_code,
                                                        std::size_t set_visual_len) noexcept;

// Pure read-only CVehicleECS component resolver matching 0x04E68150 / 0x05056860 / 0x050572A0.
[[nodiscard]] uintptr_t resolve_vehicle_ecs_component(uintptr_t vehicle_ptr,
                                                      uint8_t component_id,
                                                      uintptr_t components_per_entity_addr,
                                                      uintptr_t index_table_addr,
                                                      uintptr_t pools_addr,
                                                      VehicleHandlingMemoryReadFn read_fn) noexcept;

// Default fault-guarded process memory readers/writers (VirtualQuery + SEH on Windows).
[[nodiscard]] bool default_vehicle_handling_read(uintptr_t addr, void* dst, std::size_t size) noexcept;
[[nodiscard]] bool default_vehicle_handling_write(uintptr_t addr, const void* src, std::size_t size) noexcept;
[[nodiscard]] bool default_vehicle_handling_readable(const void* bytes, std::size_t size, void* user) noexcept;

// Registers all 11 VISE::_* vehicle handling & mod-kit introspection natives into `registry`.
[[nodiscard]] vise_status_t register_vehicle_handling_natives(NativeRegistry& registry,
                                                              VehicleHandlingNativesState& state);

} // namespace vise::core

#endif // VISE_VEHICLE_HANDLING_NATIVES_HPP
