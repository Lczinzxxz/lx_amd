#ifndef VISE_POSE_WEAPON_NATIVES_HPP
#define VISE_POSE_WEAPON_NATIVES_HPP

// Core VISE::_* built-in natives for:
//   1. Ped skeletal bone pose overrides, backed directly by VISE's verified
//      1.0.2.1 AnimPose FK pass (0x04DA5740) via AnimPoseApiExt so C++ plugins,
//      Luau scripts, and ViceHook share the same pose service seamlessly.
//   2. Live 1.0.2.1 weapon catalog inspection and verified CWeaponInfo /
//      CWeaponInfoSpec field read/write/reset (catalog pointer at 0x0A922FC0,
//      item DB base at 0x0AB83EC0, vtable RVA 0x063EA430, tag 0xE3F5F1A0).
//
// Only fields with 100% binary-verified 1.0.2.1 offsets are exposed:
//   - spec + 0x2C  (u32, rw): group_hash (GROUP_*)
//   - spec + 0x30  (u32, rw): carry_class (1 = class-1, 2 = shortarm, 3 = longarm)
//   - spec + 0x208 (u32, rw): infinite_ammo_flag (checked by SET_PED_INFINITE_AMMO)
//   - spec + 0x348 (u32, rw): weapon_flags (bit 10 longarm/shortarm, 0x410 handedness)
//   - spec + 0x362 (u8 bit 5, rw): sublethal (0 or 1; preserves other 7 bits)
//   - info + 0x110 -> slots[0] + 0x28 -> ammo + 0x20 (u32, ro): default_ammo
//   - info + 0x118 (u16, ro): ammo_slot_count

#include <vise/anim_pose.hpp>
#include <vise/fault_guard.hpp>
#include <vise/native_registry.hpp>
#include <vise/weapon_register.hpp>

#include <atomic>
#include <cstddef>
#include <cstdint>
#include <mutex>
#include <string_view>
#include <unordered_map>

namespace vise::core {

// Verified 1.0.2.1 weapon catalog & CWeaponInfo / CWeaponInfoSpec constants.
inline constexpr uintptr_t kWeaponCatalogVtableRva = 0x063EA430u;
inline constexpr uint32_t kWeaponCatalogTypeTag = 0xE3F5F1A0u;

inline constexpr std::size_t kWeaponInfoSpecOffset = 0x10u;
inline constexpr std::size_t kWeaponInfoAmmoSlotsOffset = 0x110u;
inline constexpr std::size_t kWeaponInfoAmmoSlotCountOffset = 0x118u;
inline constexpr std::size_t kWeaponSlotAmmoOffset = 0x28u;

inline constexpr std::size_t kWeaponSpecGroupHashOffset = 0x2Cu;
inline constexpr std::size_t kWeaponSpecCarryClassOffset = 0x30u;
inline constexpr std::size_t kWeaponSpecInfiniteAmmoFlagOffset = 0x208u;
inline constexpr std::size_t kWeaponSpecFlags348Offset = 0x348u;
inline constexpr std::size_t kWeaponSpecSublethalByteOffset = 0x362u;
inline constexpr uint8_t kWeaponSpecSublethalBitMask = 0x20u; // bit 5

// Owner tag used when VISE::_PED_BONE_* natives publish into AnimPoseApiExt.
inline constexpr uint64_t kPoseNativeOwnerTag = 0x56495345504F5345ull; // "VISEPOSE"

// Public VISE::_* ped bone pose native names and hashes.
inline constexpr uint64_t ped_bone_set_rotation_hash = 0x5649534550425352ull;   // "VISEPBSR"
inline constexpr const char* ped_bone_set_rotation_name = "VISE::_PED_BONE_SET_ROTATION";
inline constexpr uint64_t ped_bone_set_offset_hash = 0x564953455042534Full;     // "VISEPBSO"
inline constexpr const char* ped_bone_set_offset_name = "VISE::_PED_BONE_SET_OFFSET";
inline constexpr uint64_t ped_bone_set_scale_hash = 0x5649534550425353ull;      // "VISEPBSS"
inline constexpr const char* ped_bone_set_scale_name = "VISE::_PED_BONE_SET_SCALE";
inline constexpr uint64_t ped_bone_clear_hash = 0x564953455042434Cull;          // "VISEPBCL"
inline constexpr const char* ped_bone_clear_name = "VISE::_PED_BONE_CLEAR";
inline constexpr uint64_t ped_bone_clear_all_hash = 0x5649534550424341ull;      // "VISEPBCA"
inline constexpr const char* ped_bone_clear_all_name = "VISE::_PED_BONE_CLEAR_ALL";
inline constexpr uint64_t ped_bone_override_count_hash = 0x5649534550424F43ull; // "VISEPBOC"
inline constexpr const char* ped_bone_override_count_name = "VISE::_PED_BONE_OVERRIDE_COUNT";
inline constexpr uint64_t ped_bone_count_hash = 0x5649534550424354ull;          // "VISEPBCT"
inline constexpr const char* ped_bone_count_name = "VISE::_PED_BONE_COUNT";

// Public VISE::_* weapon info & verified field native names and hashes.
inline constexpr uint64_t weapon_info_count_hash = 0x5649534557494354ull;     // "VISEWICT"
inline constexpr const char* weapon_info_count_name = "VISE::_WEAPON_INFO_COUNT";
inline constexpr uint64_t weapon_info_hash_at_hash = 0x5649534557494841ull;   // "VISEWIHA"
inline constexpr const char* weapon_info_hash_at_name = "VISE::_WEAPON_INFO_HASH_AT";
inline constexpr uint64_t weapon_info_get_u32_hash = 0x5649534557494755ull;   // "VISEWIGU"
inline constexpr const char* weapon_info_get_u32_name = "VISE::_WEAPON_INFO_GET_U32";
inline constexpr uint64_t weapon_info_set_u32_hash = 0x5649534557495355ull;   // "VISEWISU"
inline constexpr const char* weapon_info_set_u32_name = "VISE::_WEAPON_INFO_SET_U32";
inline constexpr uint64_t weapon_info_reset_hash = 0x5649534557495253ull;     // "VISEWIRS"
inline constexpr const char* weapon_info_reset_name = "VISE::_WEAPON_INFO_RESET";
inline constexpr uint64_t weapon_info_reset_all_hash = 0x5649534557495241ull; // "VISEWIRA"
inline constexpr const char* weapon_info_reset_all_name = "VISE::_WEAPON_INFO_RESET_ALL";

// Case-insensitive ASCII JOAAT32 helper matching vise::core::joaat.
[[nodiscard]] constexpr uint32_t weapon_field_joaat(std::string_view text) noexcept
{
    uint32_t hash = 0u;
    for (std::size_t i = 0u; i < text.size(); ++i) {
        unsigned char c = static_cast<unsigned char>(text[i]);
        if (c >= static_cast<unsigned char>('A') && c <= static_cast<unsigned char>('Z'))
            c = static_cast<unsigned char>(c - static_cast<unsigned char>('A') +
                                           static_cast<unsigned char>('a'));
        hash += static_cast<uint32_t>(c);
        hash += (hash << 10u);
        hash ^= (hash >> 6u);
    }
    hash += (hash << 3u);
    hash ^= (hash >> 11u);
    hash += (hash << 15u);
    return hash;
}

// Verified CWeaponInfo / CWeaponInfoSpec field hashes accepted by
// VISE::_WEAPON_INFO_GET_U32 / _SET_U32 / _RESET.
inline constexpr uint32_t weapon_field_group_hash = weapon_field_joaat("group_hash");
inline constexpr uint32_t weapon_field_carry_class = weapon_field_joaat("carry_class");
inline constexpr uint32_t weapon_field_infinite_ammo_flag = weapon_field_joaat("infinite_ammo_flag");
inline constexpr uint32_t weapon_field_weapon_flags = weapon_field_joaat("weapon_flags");
inline constexpr uint32_t weapon_field_sublethal = weapon_field_joaat("sublethal");
inline constexpr uint32_t weapon_field_default_ammo = weapon_field_joaat("default_ammo");
inline constexpr uint32_t weapon_field_ammo_slot_count = weapon_field_joaat("ammo_slot_count");

using WeaponInfoMemoryReadFn = bool (*)(uintptr_t addr, void* dst, std::size_t size) noexcept;
using WeaponInfoMemoryWriteFn = bool (*)(uintptr_t addr, const void* src, std::size_t size) noexcept;
using PosePedOverrideCountFn = vise_status_t (*)(void* user, uint64_t ped_lo, uint64_t ped_hi,
                                                 uint32_t* out_count) noexcept;

struct PoseBoneChannelCache {
    bool has_rotation = false;
    bool has_translation = false;
    bool has_scale = false;
    PoseQuat rotation{};
    PoseVec3 translation{};
    PoseVec3 scale{1.0f, 1.0f, 1.0f};
    float weight = 1.0f;
};

struct PosePedBoneKey {
    uint64_t ped_lo = 0u;
    uint64_t ped_hi = 0u;
    uint32_t bone = 0u;

    bool operator==(const PosePedBoneKey&) const noexcept = default;
};

struct PosePedBoneKeyHash {
    std::size_t operator()(const PosePedBoneKey& k) const noexcept
    {
        const uint64_t h1 = k.ped_lo ^ (k.ped_hi * 0x9E3779B97F4A7C15ull);
        const uint64_t h2 = h1 ^ (static_cast<uint64_t>(k.bone) * 0xBF58476D1CE4E5B9ull);
        return static_cast<std::size_t>(h2 ^ (h2 >> 30u));
    }
};

struct WeaponFieldBackupKey {
    uint32_t weapon_hash = 0u;
    uint32_t field_hash = 0u;

    bool operator==(const WeaponFieldBackupKey&) const noexcept = default;
};

struct WeaponFieldBackupKeyHash {
    std::size_t operator()(const WeaponFieldBackupKey& k) const noexcept
    {
        const uint64_t combined = (static_cast<uint64_t>(k.weapon_hash) << 32u) | k.field_hash;
        return static_cast<std::size_t>(combined ^ (combined >> 33u));
    }
};

struct PoseWeaponNativesState {
    bool (*thread_ready)() noexcept = nullptr;

    // Ped bone pose bridge (shared AnimPoseApiExt owned by AnimPoseBridge).
    const AnimPoseApiExt* pose_api = nullptr;
    PosePedOverrideCountFn count_ped_overrides = nullptr;
    void* count_ped_overrides_user = nullptr;
    uint64_t pose_owner_tag = kPoseNativeOwnerTag;

    // Live 1.0.2.1 weapon catalog pointers.
    uintptr_t db_base_ptr_addr = 0u;        // &(image_base + kWeaponDbBaseRva)
    uintptr_t weapon_catalog_ptr_addr = 0u; // &(image_base + kWeaponCatalogRva)
    uintptr_t expected_vtable_addr = 0u;    // image_base + kWeaponCatalogVtableRva (0 = skip check)
    uint32_t expected_type_tag = kWeaponCatalogTypeTag;
    WeaponInfoMemoryReadFn read_bytes = nullptr;
    WeaponInfoMemoryWriteFn write_bytes = nullptr;
    void (*on_fault)(const char* stage, const void* target, const FaultReport& report) noexcept = nullptr;

    std::atomic<bool> disabled{false};

    mutable std::mutex pose_mutex{};
    std::unordered_map<PosePedBoneKey, PoseBoneChannelCache, PosePedBoneKeyHash> pose_channels{};

    mutable std::mutex weapon_mutex{};
    std::unordered_map<WeaponFieldBackupKey, uint32_t, WeaponFieldBackupKeyHash> weapon_stock{};

    // Restores every modified weapon field back to its recorded stock value and
    // clears all internal caches. Safe to call during shutdown.
    void restore_all_weapon_overrides() noexcept;
};

// Converts intrinsic XYZ Euler angles in degrees to a canonical unit quaternion
// (xyzw, w >= 0) suitable for AnimPoseManager / vise_anim_pose_override_v1.
[[nodiscard]] PoseQuat pose_euler_deg_to_quat(float rx_deg, float ry_deg, float rz_deg) noexcept;

// Default fault-guarded process memory readers/writers (VirtualQuery + SEH on Windows).
[[nodiscard]] bool default_weapon_info_read(uintptr_t addr, void* dst, std::size_t size) noexcept;
[[nodiscard]] bool default_weapon_info_write(uintptr_t addr, const void* src, std::size_t size) noexcept;

// Registers the 7 VISE::_PED_BONE_* natives into `registry`.
[[nodiscard]] vise_status_t register_ped_bone_pose_natives(NativeRegistry& registry,
                                                           PoseWeaponNativesState& state);

// Registers the 6 VISE::_WEAPON_INFO_* natives into `registry`.
[[nodiscard]] vise_status_t register_weapon_info_natives(NativeRegistry& registry,
                                                         PoseWeaponNativesState& state);

// Registers all 13 VISE::_PED_BONE_* and VISE::_WEAPON_INFO_* natives into `registry`.
[[nodiscard]] vise_status_t register_pose_weapon_natives(NativeRegistry& registry,
                                                         PoseWeaponNativesState& state);

} // namespace vise::core

#endif // VISE_POSE_WEAPON_NATIVES_HPP
