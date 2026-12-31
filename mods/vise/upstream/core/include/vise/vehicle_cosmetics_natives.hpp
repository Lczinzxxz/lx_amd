#ifndef VISE_VEHICLE_COSMETICS_NATIVES_HPP
#define VISE_VEHICLE_COSMETICS_NATIVES_HPP

// Core VISE::_* built-in natives for live custom vehicle license plates,
// read-only paint catalog (g_PaintCatalog), vehicle preset catalog
// (g_VehiclePresetCatalog), and light-group (g_LightGroupHashesByBitIdx)
// introspection on VI 1.0.2.1.
//
// Every RVA and struct offset below is verified against game_scarlett_master.exe
// build 1.0.2.1 (ImageBase=0x140000000, SizeOfImage>=0x0B06D000,
// TimeDateStamp=0x6AF783D4) in docs/re-deep/vehicle-paints-cosmetics-1.0.2.1.md:
//   - CVehicle* handle resolver:     0x00D35050 (vehicle_handling_natives.hpp)
//   - CVehicleECS_C16 (0x16):        0x04EC8C40, +0x08 taggedShaderOwner
//   - CVehicleECS_C1E (0x1E):        0x04E68150, CVehicleModComponent
//                                    +0x508 char[8] cachedPlateText,
//                                    +0x510 u8 plateDirtyFlags (bit 0)
//   - CPlateData pipeline:           0x0037D880 GetPlateData(taggedShaderOwner),
//                                    0x038A34C0 SetPlateText(plateData, ascii, 0, 8),
//                                    0x03D3B2B0 ApplyPlateShader(taggedOwner, plateData),
//                                    0x012941F0 GetPlateText(plateData) -> TLS 8B ASCII
//   - g_ItemDatabaseBase:            0x0AB83EC0 (vehicle_mod_shop.hpp)
//   - g_PaintCatalog:                0x0A922F70 (CPaintEntry 0x98B: +0x10 CPaintMeta*,
//                                    +0x19 valid==1, +0x20 paintHash, +0x2C cachedRGBA;
//                                    CPaintMeta: +0x0C staticPaletteIdx, +0x14 packedRGBA)
//   - g_VehiclePresetCatalog:        0x0A922F18 (entry +0x19 valid==1, +0x20 presetHash)
//   - g_LightGroupHashesByBitIdx:    0x0763B514 u32 count (0..64), 0x0763B528 u32* hashes

#include <vise/fault_guard.hpp>
#include <vise/game_call.hpp>
#include <vise/native_registry.hpp>
#include <vise/vehicle_handling_natives.hpp>
#include <vise/vehicle_mod_shop.hpp>

#include <atomic>
#include <cstddef>
#include <cstdint>

namespace vise::core {

// Verified 1.0.2.1 RVAs (docs/re-deep/vehicle-paints-cosmetics-1.0.2.1.md).
inline constexpr uintptr_t vehicle_ecs_c16_getter_rva = 0x04EC8C40u;
inline constexpr uintptr_t vehicle_plate_data_getter_rva = 0x0037D880u;
inline constexpr uintptr_t vehicle_plate_set_text_rva = 0x038A34C0u;
inline constexpr uintptr_t vehicle_plate_get_text_rva = 0x012941F0u;
inline constexpr uintptr_t vehicle_plate_apply_shader_rva = 0x03D3B2B0u;

inline constexpr uintptr_t vehicle_paint_catalog_rva = 0x0A922F70u;
inline constexpr uintptr_t vehicle_preset_catalog_rva = 0x0A922F18u;
inline constexpr uintptr_t vehicle_light_group_count_rva = 0x0763B514u;
inline constexpr uintptr_t vehicle_light_group_hashes_rva = 0x0763B528u;

// Verified 1.0.2.1 component and catalog layout offsets.
inline constexpr std::size_t vehicle_c16_shader_owner_offset = 0x08u;
inline constexpr std::size_t vehicle_plate_data_min_readable_bytes = 0x90u;
inline constexpr std::size_t vehicle_plate_glyphs_offset = 0x80u;
inline constexpr std::size_t vehicle_plate_font_offset = 0x88u;
inline constexpr std::size_t vehicle_plate_max_chars = 8u;

inline constexpr std::size_t vehicle_mod_cached_plate_text_offset = 0x508u;
inline constexpr std::size_t vehicle_mod_plate_dirty_flags_offset = 0x510u;
inline constexpr uint8_t vehicle_mod_plate_dirty_bit = 0x01u;

inline constexpr std::size_t paint_entry_size = 0x98u;
inline constexpr std::size_t paint_entry_meta_offset = 0x10u;
inline constexpr std::size_t paint_entry_valid_offset = 0x19u;
inline constexpr std::size_t paint_entry_hash_offset = 0x20u;
inline constexpr std::size_t paint_entry_cached_rgba_offset = 0x2Cu;
inline constexpr uint32_t paint_entry_default_cached_rgba = 0xFF000000u;

inline constexpr std::size_t paint_meta_hash_offset = 0x08u;
inline constexpr std::size_t paint_meta_static_palette_idx_offset = 0x0Cu;
inline constexpr std::size_t paint_meta_packed_rgba_offset = 0x14u;

inline constexpr uint32_t vehicle_cosmetics_max_catalog_entries = 65536u;
inline constexpr uint32_t vehicle_light_group_max_count = 64u;

// Public VISE::_* native hashes and names.
inline constexpr uint64_t set_vehicle_plate_text_hash = 0x5649534556504C53ull; // "VISEVPLS"
inline constexpr const char* set_vehicle_plate_text_name = "VISE::_SET_VEHICLE_PLATE_TEXT";

inline constexpr uint64_t get_vehicle_plate_text_hash = 0x5649534556504C47ull; // "VISEVPLG"
inline constexpr const char* get_vehicle_plate_text_name = "VISE::_GET_VEHICLE_PLATE_TEXT";

inline constexpr uint64_t get_paint_count_hash = 0x5649534556504E43ull; // "VISEVPNC"
inline constexpr const char* get_paint_count_name = "VISE::_GET_PAINT_COUNT";

inline constexpr uint64_t get_paint_info_at_hash = 0x5649534556504E41ull; // "VISEVPNA"
inline constexpr const char* get_paint_info_at_name = "VISE::_GET_PAINT_INFO_AT";

inline constexpr uint64_t get_paint_rgb_hash = 0x5649534556504E52ull; // "VISEVPNR"
inline constexpr const char* get_paint_rgb_name = "VISE::_GET_PAINT_RGB";

inline constexpr uint64_t get_vehicle_preset_count_hash = 0x5649534556505243ull; // "VISEVPRC"
inline constexpr const char* get_vehicle_preset_count_name = "VISE::_GET_VEHICLE_PRESET_COUNT";

inline constexpr uint64_t get_vehicle_preset_at_hash = 0x5649534556505241ull; // "VISEVPRA"
inline constexpr const char* get_vehicle_preset_at_name = "VISE::_GET_VEHICLE_PRESET_AT";

inline constexpr uint64_t get_vehicle_light_group_count_hash = 0x56495345564C4743ull; // "VISEVLGC"
inline constexpr const char* get_vehicle_light_group_count_name = "VISE::_GET_VEHICLE_LIGHT_GROUP_COUNT";

inline constexpr uint64_t get_vehicle_light_group_at_hash = 0x56495345564C4741ull; // "VISEVLGA"
inline constexpr const char* get_vehicle_light_group_at_name = "VISE::_GET_VEHICLE_LIGHT_GROUP_AT";

struct VehicleCosmeticsNativesState {
    bool (*thread_ready)() noexcept = nullptr;

    // Live 1.0.2.1 vehicle & CPlateData callbacks (invoked under invoke_guarded).
    uintptr_t (VISE_GAME_CALL *resolve_vehicle)(const uint64_t* scr_guid_16b) = nullptr;
    // Optional direct CVehicleECS_C16 getter (0x04EC8C40). When null, resolves C16
    // read-only via resolve_vehicle_ecs_component.
    uintptr_t (VISE_GAME_CALL *get_visual_comp_c16)(uint32_t ecs_handle) = nullptr;
    uintptr_t (VISE_GAME_CALL *get_plate_data)(void* tagged_shader_owner) = nullptr;
    int (VISE_GAME_CALL *set_plate_text)(void* plate_data, const char* ascii_text, int start_idx, int max_len) = nullptr;
    void (VISE_GAME_CALL *apply_plate_shader)(void* tagged_shader_owner, void* plate_data) = nullptr;
    // Optional CPlateData ASCII decoder (0x012941F0) used to mirror the exact
    // centered 8-char plate string back into CVehicleModComponent + 0x508.
    const char* (VISE_GAME_CALL *get_plate_text)(void* plate_data) = nullptr;

    // CVehicleECS table global addresses (0x0ABBDFE4, 0x0ABBDFF0, 0x0ABBE000).
    uintptr_t ecs_components_per_entity_addr = 0u;
    uintptr_t ecs_index_table_addr = 0u;
    uintptr_t ecs_pools_addr = 0u;

    // Offset-heap catalog and light-group global addresses.
    uintptr_t item_database_base_addr = 0u;
    uintptr_t paint_catalog_ptr_addr = 0u;
    uintptr_t vehicle_preset_catalog_ptr_addr = 0u;
    uintptr_t light_group_count_addr = 0u;
    uintptr_t light_group_hashes_ptr_addr = 0u;

    VehicleHandlingMemoryReadFn read_bytes = nullptr;
    VehicleHandlingMemoryWriteFn write_bytes = nullptr;
    void (*on_fault)(const char* stage, const void* target, const FaultReport& report) noexcept = nullptr;

    std::atomic<bool> disabled{false};
};

// Pure helper: returns true iff `text` is a non-empty NUL-terminated printable
// ASCII (0x20..0x7E) string of length 1..vehicle_plate_max_chars.
[[nodiscard]] bool is_valid_vehicle_plate_text(const char* text) noexcept;

// Registers all 9 VISE::_* vehicle plate, paint, preset, and light-group natives.
[[nodiscard]] vise_status_t register_vehicle_cosmetics_natives(
    NativeRegistry& registry,
    VehicleCosmeticsNativesState& state);

} // namespace vise::core

#endif // VISE_VEHICLE_COSMETICS_NATIVES_HPP
