#ifndef VISE_LAW_NATIVES_HPP
#define VISE_LAW_NATIVES_HPP

// Core VISE::_LAW_* built-in natives for VI 1.0.2.1 Law / Wanted / Incident
// introspection and verified flag control.
//
// Every RVA and struct offset below is verified against game_scarlett_master.exe
// build 1.0.2.1 (ImageBase=0x140000000, SizeOfImage>=0x0B06D000,
// TimeDateStamp=0x6AF783D4; see docs/re-deep/law-peds-world-1.0.2.1.md):
//   - ResolvePed (16B scrGuid -> CPed*)      : RVA 0x0526E340
//   - CPed::m_ecsHandle                      : +0x9C (u32, domain 0x60000)
//   - CPedECS_C4A getter (ecsHandle -> C4A*) : RVA 0x04F68B80 (alt 0x00D01E10)
//   - CPedECS_C4A + 0x0010 m_lawFlags        : u32 (12 verified bits)
//   - CPedECS_C4A + 0x56F0/+0x58D0/+0x5AB0   : u32[3] m_activeIncidentHandles (stride 0x1E0)
//   - CPedECS_C4A + 0x5DD9 m_numLawPursuers  : u8
//   - CPedECS_C4A + 0x5F28 m_wantedScore     : i32
//   - CPedECS_C4A + 0x5F2C m_wantedLevel     : i32 (0..6)
//   - CPedECS_C4A + 0xCC80 m_threatState     : i32
//   - g_MaxWantedLevel                       : RVA 0x0A0206CC (i32, 0..6)
//   - g_IncidentPool                         : RVA 0x0A02CEB8
//   - ResolveIncidentHandle(u32 h, bool inc) : RVA 0x052FB8A0
//   - CIncident + 0x2B58 m_incidentType      : i32 (1 = law/wanted incident)
//   - CIncident + 0x2C2C m_incidentId        : i32
//
// Registered VISE::_LAW_* built-in natives:
//   VISE::_LAW_GET_PED_STATE       (h->b,i32,i32,i32)
//   VISE::_LAW_GET_PED_FLAGS       (h->b,u32)
//   VISE::_LAW_SET_PED_FLAG        (h,i32,b->b)
//   VISE::_LAW_GET_MAX_WANTED      (->i32)
//   VISE::_LAW_GET_THREAT_STATE    (h->i32)
//   VISE::_LAW_GET_PED_INCIDENT_ID (h->i32)

#include <vise/fault_guard.hpp>
#include <vise/game_call.hpp>
#include <vise/native_registry.hpp>

#include <array>
#include <atomic>
#include <cstddef>
#include <cstdint>

namespace vise::core {

// Minimum PE image size covering stock 1.0.2.1 (0x0B06D000) and native builds (>= 0x0B06D000).
inline constexpr uint32_t law_min_image_size = 0x0B06D000u;

// Verified 1.0.2.1 RVAs.
inline constexpr uintptr_t law_resolve_ped_rva = 0x0526E340u;
inline constexpr uintptr_t law_cped_ecs_c4a_getter_rva = 0x04F68B80u;
inline constexpr uintptr_t law_cped_ecs_c4a_getter_alt_rva = 0x00D01E10u;
inline constexpr uintptr_t law_resolve_incident_handle_rva = 0x052FB8A0u;
inline constexpr uintptr_t law_max_wanted_level_rva = 0x0A0206CCu;
inline constexpr uintptr_t law_incident_pool_rva = 0x0A02CEB8u;

// Verified 1.0.2.1 CPed, CPedECS_C4A, and CIncident offsets.
inline constexpr std::size_t law_ped_ecs_handle_offset = 0x9Cu;
inline constexpr std::size_t law_c4a_flags_offset = 0x10u;
inline constexpr std::size_t law_c4a_incident_slot0_offset = 0x56F0u;
inline constexpr std::size_t law_c4a_incident_slot1_offset = 0x58D0u;
inline constexpr std::size_t law_c4a_incident_slot2_offset = 0x5AB0u;
inline constexpr std::size_t law_c4a_incident_slot_stride = 0x1E0u;
inline constexpr std::size_t law_c4a_incident_slot_count = 3u;
inline constexpr std::size_t law_c4a_num_pursuers_offset = 0x5DD9u;
inline constexpr std::size_t law_c4a_wanted_score_offset = 0x5F28u;
inline constexpr std::size_t law_c4a_wanted_level_offset = 0x5F2Cu;
inline constexpr std::size_t law_c4a_threat_state_offset = 0xCC80u;

inline constexpr std::size_t law_incident_type_offset = 0x2B58u;
inline constexpr int32_t law_incident_type_law = 1;
inline constexpr std::size_t law_incident_id_offset = 0x2C2Cu;
inline constexpr uint32_t law_invalid_incident_handle = 0x1FFFFu;
inline constexpr int32_t law_max_wanted_level_cap = 6;

// The 12 binary-verified m_lawFlags bit positions in CPedECS_C4A + 0x10.
inline constexpr std::array<int32_t, 12> law_verified_flag_bits = {
    4, 5, 6, 11, 18, 20, 22, 23, 24, 25, 26, 27,
};

inline constexpr uint32_t law_allowed_flags_mask =
    (1u << 4u) | (1u << 5u) | (1u << 6u) | (1u << 11u) | (1u << 18u) | (1u << 20u) |
    (1u << 22u) | (1u << 23u) | (1u << 24u) | (1u << 25u) | (1u << 26u) | (1u << 27u);
static_assert(law_allowed_flags_mask == 0x0FD40870u);

// Public VISE::_LAW_* native names and 64-bit hashes.
inline constexpr uint64_t law_get_ped_state_hash = 0x564953454C415753ull; // "VISELAWS"
inline constexpr const char* law_get_ped_state_name = "VISE::_LAW_GET_PED_STATE";

inline constexpr uint64_t law_get_ped_flags_hash = 0x564953454C415746ull; // "VISELAWF"
inline constexpr const char* law_get_ped_flags_name = "VISE::_LAW_GET_PED_FLAGS";

inline constexpr uint64_t law_set_ped_flag_hash = 0x564953454C415742ull; // "VISELAWB"
inline constexpr const char* law_set_ped_flag_name = "VISE::_LAW_SET_PED_FLAG";

inline constexpr uint64_t law_get_max_wanted_hash = 0x564953454C41574Dull; // "VISELAWM"
inline constexpr const char* law_get_max_wanted_name = "VISE::_LAW_GET_MAX_WANTED";

inline constexpr uint64_t law_get_threat_state_hash = 0x564953454C415754ull; // "VISELAWT"
inline constexpr const char* law_get_threat_state_name = "VISE::_LAW_GET_THREAT_STATE";

inline constexpr uint64_t law_get_ped_incident_id_hash = 0x564953454C415749ull; // "VISELAWI"
inline constexpr const char* law_get_ped_incident_id_name = "VISE::_LAW_GET_PED_INCIDENT_ID";

using LawMemoryReadFn = bool (*)(uintptr_t addr, void* dst, std::size_t size) noexcept;
using LawMemoryWriteFn = bool (*)(uintptr_t addr, const void* src, std::size_t size) noexcept;

struct LawNativesGame {
    uint64_t image_base = 0u;
    uint32_t image_size = 0u;
    uintptr_t max_wanted_level_addr = 0u;
    uintptr_t incident_pool_addr = 0u;
    uintptr_t (VISE_GAME_CALL *resolve_ped)(const uint64_t* scr_guid_16b) = nullptr;
    uintptr_t (VISE_GAME_CALL *get_c4a)(uint32_t ecs_handle) = nullptr;
    uintptr_t (VISE_GAME_CALL *resolve_incident)(uint32_t handle, bool include_inactive) = nullptr;
};

struct LawNativesState {
    LawNativesGame game{};
    bool (*thread_ready)() noexcept = nullptr;
    LawMemoryReadFn read_bytes = nullptr;
    LawMemoryWriteFn write_bytes = nullptr;
    void (*on_fault)(const char* stage, const void* target,
                     const FaultReport& report) noexcept = nullptr;
    std::atomic<bool> disabled{false};
};

// Returns true iff `bit_index` is one of the 12 binary-verified m_lawFlags bit indices.
[[nodiscard]] constexpr bool law_flag_bit_is_verified(int32_t bit_index) noexcept
{
    if (bit_index < 0 || bit_index >= 32)
        return false;
    return (law_allowed_flags_mask & (1u << static_cast<uint32_t>(bit_index))) != 0u;
}

// Resolves 1.0.2.1 law/wanted helper functions and globals from `image_base` / `image_size`.
// Supports stock 1.0.2.1 (0x0B06D000) and native builds with extended image_size (>= 0x0B06D000).
[[nodiscard]] bool resolve_law_natives(uint64_t image_base,
                                       uint32_t image_size,
                                       LawNativesGame& out) noexcept;

// Default fault-guarded process memory reader/writer (VirtualQuery + SEH on Windows).
[[nodiscard]] bool default_law_read(uintptr_t addr, void* dst, std::size_t size) noexcept;
[[nodiscard]] bool default_law_write(uintptr_t addr, const void* src, std::size_t size) noexcept;

// Registers all 6 VISE::_LAW_* built-in natives into `registry`.
[[nodiscard]] vise_status_t register_law_natives(NativeRegistry& registry,
                                                 LawNativesState& state);

} // namespace vise::core

#endif // VISE_LAW_NATIVES_HPP
