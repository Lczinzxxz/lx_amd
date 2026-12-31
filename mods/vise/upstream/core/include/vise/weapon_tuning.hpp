#pragma once

/*
 * VISE Live CWeaponInfo / Weapon Ballistics & Tuning Engine (VI 1.0.2.1).
 *
 * Clean-room MIT implementation providing:
 *  - Safe SEH / VirtualQuery-guarded live lookup of CWeaponInfo* and its
 *    verified sub-structs (CWeaponInfoSpec, CWeaponAccuracyInfo,
 *    CWeaponClipContainer, CAmmoInfoSpec, CAmmoBallisticsSpec, range and force
 *    override blocks) by JOAAT32 weapon hash directly from the live weapon
 *    catalog (catalog pointer RVA 0x0A922FC0, DB base RVA 0x0AB83EC0, vtable
 *    RVA 0x063EA430, type tag 0xE3F5F1A0).
 *  - Binary-verified descriptor table of 33 tunable ballistics, recoil,
 *    accuracy, range, lock-on, clip, batch, penetration, timing, and impact
 *    force fields with explicit scalar types and safe range bounds.
 *  - Per-owner (owner_id) stacked override ledger that captures pristine stock
 *    game values on first touch, supports multiple independent mods stacking
 *    overrides cleanly, and restores pristine values on reset_field,
 *    clear_owner (hot-reload / unload), reset_all, or shutdown.
 *  - Versioned, size-safe C ABI bridge table (vise_weapon_tuning_api_v1)
 *    exportable via vise_core_get_weapon_tuning_api_v1 without altering
 *    public SDK ABI 1.10.
 */

#include <vise.h>

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

#define VISE_WEAPON_TUNING_API_VERSION 1u
#define VISE_WEAPON_TUNING_FIELD_NAME_MAX 64u

typedef enum vise_weapon_tuning_scalar_type {
    VISE_WEAPON_TUNING_SCALAR_F32 = 0,
    VISE_WEAPON_TUNING_SCALAR_U32 = 1,
    VISE_WEAPON_TUNING_SCALAR_I32 = 2
} vise_weapon_tuning_scalar_type_t;

typedef enum vise_weapon_tuning_target_block {
    VISE_WEAPON_TUNING_TARGET_WEAPON_INFO = 0,          /* CWeaponInfo* */
    VISE_WEAPON_TUNING_TARGET_WEAPON_SPEC = 1,          /* *(info + 0x10) */
    VISE_WEAPON_TUNING_TARGET_ACCURACY_INFO = 2,        /* *(info + 0x68) */
    VISE_WEAPON_TUNING_TARGET_CLIP_ENTRY = 3,           /* *(*(info + 0xE8) + 0x00) */
    VISE_WEAPON_TUNING_TARGET_AMMO_SPEC = 4,            /* *(ammo_slots[0] + 0x10) */
    VISE_WEAPON_TUNING_TARGET_AMMO_BALLISTICS_SPEC = 5, /* *(*(ammo_slots[0] + 0x30) + 0x10) */
    VISE_WEAPON_TUNING_TARGET_RANGE_BLOCK = 6,          /* ammo_spec->+0xE8 or spec + 0x194 */
    VISE_WEAPON_TUNING_TARGET_FORCE_BLOCK = 7           /* ammo_spec->+0x100 or spec + 0xD0 */
} vise_weapon_tuning_target_block_t;

typedef enum vise_weapon_tuning_field_id {
    VISE_WEAPON_FIELD_INVALID = 0,

    /* Damage & damage falloff */
    VISE_WEAPON_FIELD_DAMAGE = 1,
    VISE_WEAPON_FIELD_DAMAGE_FALLOFF_RANGE_SCALE = 2,

    /* Clip, batch & penetration */
    VISE_WEAPON_FIELD_CLIP_SIZE = 3,
    VISE_WEAPON_FIELD_BULLETS_IN_BATCH = 4,
    VISE_WEAPON_FIELD_MAX_PENETRATIONS = 5,
    VISE_WEAPON_FIELD_BATCH_SPREAD = 6,

    /* Fire timing */
    VISE_WEAPON_FIELD_TIME_BETWEEN_SHOTS = 7,
    VISE_WEAPON_FIELD_COOLDOWN_TIME = 8,

    /* Range & lock-on range */
    VISE_WEAPON_FIELD_LOCK_ON_RANGE = 9,
    VISE_WEAPON_FIELD_LOCK_ON_RANGE_IN_VEHICLE = 10,
    VISE_WEAPON_FIELD_WEAPON_RANGE = 11,
    VISE_WEAPON_FIELD_VEHICLE_WEAPON_RANGE = 12,

    /* Accuracy & spread */
    VISE_WEAPON_FIELD_ACCURACY_SPREAD = 13,
    VISE_WEAPON_FIELD_RUN_AND_GUN_ACCURACY_MODIFIER = 14,
    VISE_WEAPON_FIELD_ACCURACY_FALLOFF_RANGE_START = 15,
    VISE_WEAPON_FIELD_ACCURACY_FALLOFF_RANGE_END = 16,
    VISE_WEAPON_FIELD_ACCURACY_FALLOFF_MIN = 17,

    /* Recoil & headshot accuracy thresholds */
    VISE_WEAPON_FIELD_RECOIL_ACCURACY_MIN = 18,
    VISE_WEAPON_FIELD_RECOIL_ACCURACY_MAX = 19,
    VISE_WEAPON_FIELD_RECOIL_ERROR_TIME = 20,
    VISE_WEAPON_FIELD_RECOIL_RECOVERY_RATE = 21,
    VISE_WEAPON_FIELD_RECOIL_ACCURACY_HEADSHOT_AI = 22,
    VISE_WEAPON_FIELD_RECOIL_ACCURACY_HEADSHOT_PLAYER = 23,

    /* Impact force / impulse & force falloff */
    VISE_WEAPON_FIELD_FORCE = 24,
    VISE_WEAPON_FIELD_FORCE_FALLOFF_RANGE_START = 25,
    VISE_WEAPON_FIELD_FORCE_FALLOFF_RANGE_END = 26,
    VISE_WEAPON_FIELD_FORCE_FALLOFF_MIN = 27,
    VISE_WEAPON_FIELD_FORCE_MAX_STRENGTH_MULT = 28,
    VISE_WEAPON_FIELD_AMMO_FORCE_MODIFIER = 29,
    VISE_WEAPON_FIELD_BALLISTICS_FORCE_MODIFIER = 30,
    VISE_WEAPON_FIELD_VEHICLE_IMPACT_FORCE = 31,

    /* Classification & flags */
    VISE_WEAPON_FIELD_FIRE_TYPE = 32,
    VISE_WEAPON_FIELD_WEAPON_FLAGS = 33,

    VISE_WEAPON_FIELD_COUNT = 33
} vise_weapon_tuning_field_id_t;

enum {
    VISE_WEAPON_TUNING_DESC_FLAG_NONE = 0u,
    VISE_WEAPON_TUNING_DESC_FLAG_BITMASK = 1u << 0u,
    VISE_WEAPON_TUNING_DESC_FLAG_OPTIONAL_SUBSTRUCT = 1u << 1u
};

enum {
    /* Reject finite out-of-range values with VISE_ERR_INVALID_ARG. */
    VISE_WEAPON_TUNING_SET_STRICT = 0u,
    /* Clamp finite out-of-range values into [min_value, max_value]. */
    VISE_WEAPON_TUNING_SET_CLAMP = 1u << 0u
};

typedef struct vise_weapon_tuning_field_desc_v1 {
    uint32_t size;         /* sizeof(vise_weapon_tuning_field_desc_v1) */
    uint32_t field_id;     /* vise_weapon_tuning_field_id_t */
    uint32_t scalar_type;  /* vise_weapon_tuning_scalar_type_t */
    uint32_t target_block; /* vise_weapon_tuning_target_block_t */
    uint32_t byte_offset;  /* verified offset within target_block */
    uint32_t flags;        /* VISE_WEAPON_TUNING_DESC_FLAG_* */
    double   min_value;    /* inclusive lower safe bound */
    double   max_value;    /* inclusive upper safe bound */
    char     name[VISE_WEAPON_TUNING_FIELD_NAME_MAX]; /* canonical snake_case name */
} vise_weapon_tuning_field_desc_v1;

typedef struct vise_weapon_tuning_value_v1 {
    uint32_t size;        /* sizeof(vise_weapon_tuning_value_v1) */
    uint32_t scalar_type; /* vise_weapon_tuning_scalar_type_t */
    float    f32_value;
    uint32_t u32_value;
    int32_t  i32_value;
    uint32_t reserved0;
} vise_weapon_tuning_value_v1;

typedef struct vise_weapon_tuning_stats_v1 {
    uint32_t size;               /* sizeof(vise_weapon_tuning_stats_v1) */
    int32_t  available;          /* non-zero when catalog binding is active */
    uint32_t weapons_discovered; /* valid weapons observed on last catalog scan */
    uint32_t active_overrides;   /* total (owner, weapon, field) entries in ledger */
    uint32_t tracked_slots;      /* unique (weapon, field) slots with pristine backups */
    uint32_t active_owners;      /* distinct owners currently holding >= 1 override */
    uint64_t reads;
    uint64_t writes;
    uint64_t restores;
    uint64_t faults;
} vise_weapon_tuning_stats_v1;

typedef struct vise_weapon_tuning_api_v1 {
    uint32_t size;    /* sizeof(vise_weapon_tuning_api_v1) */
    uint32_t version; /* VISE_WEAPON_TUNING_API_VERSION */
    void*    ctx;

    int32_t (VISE_CALL* is_available)(void* ctx);

    /* Copies up to cap field descriptors into out[0 .. *out_count).
       Each out[i].size must be >= sizeof(vise_weapon_tuning_field_desc_v1).
       When cap == 0, out is not read and *out_count receives total field count. */
    vise_status_t (VISE_CALL* list_fields)(
        void* ctx,
        vise_weapon_tuning_field_desc_v1* out,
        uint32_t cap,
        uint32_t* out_count);

    /* Resolves a field descriptor by canonical name or case-insensitive alias. */
    vise_status_t (VISE_CALL* find_field)(
        void* ctx,
        const char* name,
        vise_weapon_tuning_field_desc_v1* out);

    /* Enumerates valid weapon hashes from the live catalog.
       When cap == 0, out_hashes is not read and *out_count receives total count. */
    vise_status_t (VISE_CALL* list_weapons)(
        void* ctx,
        uint32_t* out_hashes,
        uint32_t cap,
        uint32_t* out_count);

    /* Reads the current live field value for weapon_hash. */
    vise_status_t (VISE_CALL* get_field)(
        void* ctx,
        uint32_t weapon_hash,
        uint32_t field_id,
        vise_weapon_tuning_value_v1* out);

    /* Reads the pristine stock value captured before VISE overrides (or the
       current live value if no override has touched this weapon/field yet). */
    vise_status_t (VISE_CALL* get_original_field)(
        void* ctx,
        uint32_t weapon_hash,
        uint32_t field_id,
        vise_weapon_tuning_value_v1* out);

    /* Applies a stacked override for non-zero owner_id, capturing the pristine
       stock value on first touch. flags is VISE_WEAPON_TUNING_SET_STRICT or
       VISE_WEAPON_TUNING_SET_CLAMP. Non-finite floats are always rejected. */
    vise_status_t (VISE_CALL* set_field)(
        void* ctx,
        uint64_t owner_id,
        uint32_t weapon_hash,
        uint32_t field_id,
        const vise_weapon_tuning_value_v1* value,
        uint32_t flags);

    /* Removes owner_id's override on (weapon_hash, field_id), restoring either
       the next remaining owner's stacked value or the pristine stock value. */
    vise_status_t (VISE_CALL* reset_field)(
        void* ctx,
        uint64_t owner_id,
        uint32_t weapon_hash,
        uint32_t field_id);

    /* Removes all overrides owned by owner_id, restoring next owners or
       pristine stock values. Returns number of owner overrides removed. */
    uint32_t (VISE_CALL* clear_owner)(void* ctx, uint64_t owner_id);

    /* Restores every overridden field across all owners back to pristine stock
       values. Returns number of weapon/field slots restored. */
    uint32_t (VISE_CALL* reset_all)(void* ctx);

    /* Copies current telemetry snapshot into out (out->size >= sizeof). */
    vise_status_t (VISE_CALL* stats)(void* ctx, vise_weapon_tuning_stats_v1* out);
} vise_weapon_tuning_api_v1;

#ifdef __cplusplus
}
#endif

#ifdef __cplusplus

#include <atomic>
#include <cstddef>
#include <cstdint>
#include <mutex>
#include <string_view>
#include <unordered_map>
#include <vector>

static_assert(sizeof(void*) == 8u, "vise_weapon_tuning_api_v1 is a 64-bit table");

static_assert(offsetof(vise_weapon_tuning_field_desc_v1, size) == 0u);
static_assert(offsetof(vise_weapon_tuning_field_desc_v1, field_id) == 4u);
static_assert(offsetof(vise_weapon_tuning_field_desc_v1, scalar_type) == 8u);
static_assert(offsetof(vise_weapon_tuning_field_desc_v1, target_block) == 12u);
static_assert(offsetof(vise_weapon_tuning_field_desc_v1, byte_offset) == 16u);
static_assert(offsetof(vise_weapon_tuning_field_desc_v1, flags) == 20u);
static_assert(offsetof(vise_weapon_tuning_field_desc_v1, min_value) == 24u);
static_assert(offsetof(vise_weapon_tuning_field_desc_v1, max_value) == 32u);
static_assert(offsetof(vise_weapon_tuning_field_desc_v1, name) == 40u);
static_assert(sizeof(vise_weapon_tuning_field_desc_v1) == 104u);

static_assert(offsetof(vise_weapon_tuning_value_v1, size) == 0u);
static_assert(offsetof(vise_weapon_tuning_value_v1, scalar_type) == 4u);
static_assert(offsetof(vise_weapon_tuning_value_v1, f32_value) == 8u);
static_assert(offsetof(vise_weapon_tuning_value_v1, u32_value) == 12u);
static_assert(offsetof(vise_weapon_tuning_value_v1, i32_value) == 16u);
static_assert(offsetof(vise_weapon_tuning_value_v1, reserved0) == 20u);
static_assert(sizeof(vise_weapon_tuning_value_v1) == 24u);

static_assert(offsetof(vise_weapon_tuning_stats_v1, size) == 0u);
static_assert(offsetof(vise_weapon_tuning_stats_v1, available) == 4u);
static_assert(offsetof(vise_weapon_tuning_stats_v1, weapons_discovered) == 8u);
static_assert(offsetof(vise_weapon_tuning_stats_v1, active_overrides) == 12u);
static_assert(offsetof(vise_weapon_tuning_stats_v1, tracked_slots) == 16u);
static_assert(offsetof(vise_weapon_tuning_stats_v1, active_owners) == 20u);
static_assert(offsetof(vise_weapon_tuning_stats_v1, reads) == 24u);
static_assert(offsetof(vise_weapon_tuning_stats_v1, writes) == 32u);
static_assert(offsetof(vise_weapon_tuning_stats_v1, restores) == 40u);
static_assert(offsetof(vise_weapon_tuning_stats_v1, faults) == 48u);
static_assert(sizeof(vise_weapon_tuning_stats_v1) == 56u);

static_assert(offsetof(vise_weapon_tuning_api_v1, size) == 0u);
static_assert(offsetof(vise_weapon_tuning_api_v1, version) == 4u);
static_assert(offsetof(vise_weapon_tuning_api_v1, ctx) == 8u);
static_assert(offsetof(vise_weapon_tuning_api_v1, is_available) == 16u);
static_assert(offsetof(vise_weapon_tuning_api_v1, list_fields) == 24u);
static_assert(offsetof(vise_weapon_tuning_api_v1, find_field) == 32u);
static_assert(offsetof(vise_weapon_tuning_api_v1, list_weapons) == 40u);
static_assert(offsetof(vise_weapon_tuning_api_v1, get_field) == 48u);
static_assert(offsetof(vise_weapon_tuning_api_v1, get_original_field) == 56u);
static_assert(offsetof(vise_weapon_tuning_api_v1, set_field) == 64u);
static_assert(offsetof(vise_weapon_tuning_api_v1, reset_field) == 72u);
static_assert(offsetof(vise_weapon_tuning_api_v1, clear_owner) == 80u);
static_assert(offsetof(vise_weapon_tuning_api_v1, reset_all) == 88u);
static_assert(offsetof(vise_weapon_tuning_api_v1, stats) == 96u);
static_assert(sizeof(vise_weapon_tuning_api_v1) == 104u);

namespace vise::core {

// ---------------------------------------------------------------------------
// Binary-verified VI 1.0.2.1 RVAs and CWeaponInfo layout constants
// (game_scarlett_master.exe, ImageBase 0x140000000, SizeOfImage 0x0B06D000).
// ---------------------------------------------------------------------------

inline constexpr uint32_t kWeaponTuningExpectedImageSize = 0x0B06D000u;
inline constexpr uint32_t kWeaponTuningExpectedTimestamp = 0x6AF783D4u;

inline constexpr uintptr_t kWeaponTuningCatalogRva = 0x0A922FC0u;
inline constexpr uintptr_t kWeaponTuningDbBaseRva = 0x0AB83EC0u;
inline constexpr uintptr_t kWeaponTuningCatalogVtableRva = 0x063EA430u;
inline constexpr uint32_t kWeaponTuningCatalogTypeTag = 0xE3F5F1A0u;
inline constexpr uint32_t kWeaponTuningMaxCatalogRows = 4096u;

// Catalog header & entry layout (verified via 0x00081790 & 0x011FFE60).
inline constexpr std::size_t kWeaponTuningCatalogVtableOffset = 0x00u;
inline constexpr std::size_t kWeaponTuningCatalogTagOffset = 0x08u;
inline constexpr std::size_t kWeaponTuningCatalogCapacityOffset = 0x10u;
inline constexpr std::size_t kWeaponTuningCatalogCountOffset = 0x14u;
inline constexpr std::size_t kWeaponTuningCatalogOffsetsPtrOffset = 0x18u;
inline constexpr std::size_t kWeaponTuningCatalogSortedOffset = 0x20u;
inline constexpr std::size_t kWeaponTuningCatalogDirtyOffset = 0x21u;

inline constexpr std::size_t kWeaponTuningEntryValidOffset = 0x19u;
inline constexpr std::size_t kWeaponTuningEntryKeyOffset = 0x20u;
inline constexpr std::size_t kWeaponTuningEntryInfoPtrOffset = 0x28u;
inline constexpr std::size_t kWeaponTuningEntrySize = 0xA0u;

// CWeaponInfo sub-struct pointer offsets.
inline constexpr std::size_t kWeaponTuningInfoSpecOffset = 0x10u;
inline constexpr std::size_t kWeaponTuningInfoHashOffset = 0x20u;
inline constexpr std::size_t kWeaponTuningInfoFallOffRangeScaleOffset = 0x28u;
inline constexpr std::size_t kWeaponTuningInfoAccuracyOffset = 0x68u;
inline constexpr std::size_t kWeaponTuningInfoClipContainerOffset = 0xE8u;
inline constexpr std::size_t kWeaponTuningInfoAmmoSlotsOffset = 0x110u;
inline constexpr std::size_t kWeaponTuningInfoAmmoSlotCountOffset = 0x118u;

// CWeaponClipContainer & CWeaponClipEntry offsets (0x012E12F4..0x012E1317).
inline constexpr std::size_t kWeaponTuningClipContainerEntriesOffset = 0x00u;
inline constexpr std::size_t kWeaponTuningClipContainerCountOffset = 0x08u;
inline constexpr std::size_t kWeaponTuningClipEntrySizeOffset = 0x10u;

// CAmmoSlot / CAmmoInfoSpec / CAmmoBallisticsSpec offsets.
inline constexpr std::size_t kWeaponTuningAmmoSlotSpecOffset = 0x10u;
inline constexpr std::size_t kWeaponTuningAmmoSlotBallisticsOffset = 0x30u;
inline constexpr std::size_t kWeaponTuningAmmoSpecDamageOffset = 0x18u;
inline constexpr std::size_t kWeaponTuningAmmoSpecFireTypeOffset = 0x1Cu;
inline constexpr std::size_t kWeaponTuningAmmoSpecForceModifierOffset = 0x8Cu;
inline constexpr std::size_t kWeaponTuningAmmoSpecRangeBlockOverrideOffset = 0xE8u;
inline constexpr std::size_t kWeaponTuningAmmoSpecForceBlockOverrideOffset = 0x100u;

inline constexpr std::size_t kWeaponTuningBallisticsSpecPtrOffset = 0x10u;
inline constexpr std::size_t kWeaponTuningBallisticsForceModifierOffset = 0x24u;
inline constexpr std::size_t kWeaponTuningBallisticsMaxPenetrationsOffset = 0x48u;
inline constexpr std::size_t kWeaponTuningBallisticsBulletsInBatchOffset = 0x4Cu;

// CWeaponInfoSpec inline block bases & direct field offsets.
inline constexpr std::size_t kWeaponTuningSpecForceBlockBaseOffset = 0xD0u;
inline constexpr std::size_t kWeaponTuningSpecVehicleImpactForceOffset = 0x114u;
inline constexpr std::size_t kWeaponTuningSpecBatchSpreadOffset = 0x130u;
inline constexpr std::size_t kWeaponTuningSpecTimeBetweenShotsOffset = 0x170u;
inline constexpr std::size_t kWeaponTuningSpecCooldownTimeOffset = 0x174u;
inline constexpr std::size_t kWeaponTuningSpecRangeBlockBaseOffset = 0x194u;
inline constexpr std::size_t kWeaponTuningSpecWeaponFlagsOffset = 0x348u;

// WeaponRangeBlock relative offsets (spec + 0x194 or ammo_spec->+0xE8).
inline constexpr std::size_t kWeaponTuningRangeLockOnOffset = 0x00u;
inline constexpr std::size_t kWeaponTuningRangeLockOnInVehicleOffset = 0x04u;
inline constexpr std::size_t kWeaponTuningRangeWeaponOffset = 0x10u;
inline constexpr std::size_t kWeaponTuningRangeVehicleWeaponOffset = 0x1Cu;

// WeaponForceBlock relative offsets (spec + 0xD0 or ammo_spec->+0x100).
inline constexpr std::size_t kWeaponTuningForceBaseOffset = 0x04u;
inline constexpr std::size_t kWeaponTuningForceFallOffRangeStartOffset = 0x24u;
inline constexpr std::size_t kWeaponTuningForceFallOffRangeEndOffset = 0x28u;
inline constexpr std::size_t kWeaponTuningForceFallOffMinOffset = 0x2Cu;
inline constexpr std::size_t kWeaponTuningForceMaxStrengthMultOffset = 0x30u;

// CWeaponAccuracyInfo offsets (*(info + 0x68)).
inline constexpr std::size_t kWeaponTuningAccuracySpreadOffset = 0x24u;
inline constexpr std::size_t kWeaponTuningAccuracyRunAndGunOffset = 0x3Cu;
inline constexpr std::size_t kWeaponTuningAccuracyRecoilMinOffset = 0x4Cu;
inline constexpr std::size_t kWeaponTuningAccuracyRecoilMaxOffset = 0x50u;
inline constexpr std::size_t kWeaponTuningAccuracyRecoilErrorTimeOffset = 0x54u;
inline constexpr std::size_t kWeaponTuningAccuracyRecoilRecoveryRateOffset = 0x58u;
inline constexpr std::size_t kWeaponTuningAccuracyHeadshotAiOffset = 0x60u;
inline constexpr std::size_t kWeaponTuningAccuracyHeadshotPlayerOffset = 0x64u;
inline constexpr std::size_t kWeaponTuningAccuracyFallOffStartOffset = 0x74u;
inline constexpr std::size_t kWeaponTuningAccuracyFallOffEndOffset = 0x78u;
inline constexpr std::size_t kWeaponTuningAccuracyFallOffMinOffset = 0x7Cu;

using WeaponTuningReadFn = bool (*)(void* user, uintptr_t addr, void* dst, std::size_t size) noexcept;
using WeaponTuningWriteFn = bool (*)(void* user, uintptr_t addr, const void* src, std::size_t size) noexcept;

struct WeaponTuningMemoryOps {
    WeaponTuningReadFn read = nullptr;
    WeaponTuningWriteFn write = nullptr;
    void* user = nullptr;
};

struct WeaponTuningFieldDescriptor {
    vise_weapon_tuning_field_id_t id = VISE_WEAPON_FIELD_INVALID;
    const char* name = "";
    vise_weapon_tuning_target_block_t target = VISE_WEAPON_TUNING_TARGET_WEAPON_INFO;
    std::size_t byte_offset = 0u;
    vise_weapon_tuning_scalar_type_t scalar_type = VISE_WEAPON_TUNING_SCALAR_F32;
    double min_value = 0.0;
    double max_value = 0.0;
    uint32_t flags = VISE_WEAPON_TUNING_DESC_FLAG_NONE;
};

// Default platform fault-guarded memory ops (VirtualQuery + SEH on Windows,
// POSIX fault guard on non-Windows).
[[nodiscard]] bool default_weapon_tuning_read(
    void* user, uintptr_t addr, void* dst, std::size_t size) noexcept;
[[nodiscard]] bool default_weapon_tuning_write(
    void* user, uintptr_t addr, const void* src, std::size_t size) noexcept;

// Pure descriptor table queries (usable offline with no game image attached).
[[nodiscard]] const WeaponTuningFieldDescriptor* weapon_tuning_field_table(
    std::size_t& out_count) noexcept;
[[nodiscard]] const WeaponTuningFieldDescriptor* weapon_tuning_find_field(
    vise_weapon_tuning_field_id_t id) noexcept;
[[nodiscard]] const WeaponTuningFieldDescriptor* weapon_tuning_find_field_by_name(
    std::string_view name) noexcept;

// Value helper constructors.
[[nodiscard]] inline vise_weapon_tuning_value_v1 make_weapon_tuning_f32(float v) noexcept
{
    vise_weapon_tuning_value_v1 out{};
    out.size = static_cast<uint32_t>(sizeof(out));
    out.scalar_type = static_cast<uint32_t>(VISE_WEAPON_TUNING_SCALAR_F32);
    out.f32_value = v;
    return out;
}

[[nodiscard]] inline vise_weapon_tuning_value_v1 make_weapon_tuning_u32(uint32_t v) noexcept
{
    vise_weapon_tuning_value_v1 out{};
    out.size = static_cast<uint32_t>(sizeof(out));
    out.scalar_type = static_cast<uint32_t>(VISE_WEAPON_TUNING_SCALAR_U32);
    out.u32_value = v;
    return out;
}

[[nodiscard]] inline vise_weapon_tuning_value_v1 make_weapon_tuning_i32(int32_t v) noexcept
{
    vise_weapon_tuning_value_v1 out{};
    out.size = static_cast<uint32_t>(sizeof(out));
    out.scalar_type = static_cast<uint32_t>(VISE_WEAPON_TUNING_SCALAR_I32);
    out.i32_value = v;
    return out;
}

class WeaponTuningManager {
public:
    WeaponTuningManager() noexcept;
    ~WeaponTuningManager() noexcept;

    WeaponTuningManager(const WeaponTuningManager&) = delete;
    WeaponTuningManager& operator=(const WeaponTuningManager&) = delete;

    // Binds to a live VI 1.0.2.1 game image. If coff_timestamp != 0, it
    // must match kWeaponTuningExpectedTimestamp. Returns VISE_OK when bound.
    vise_status_t attach_game_image(
        uintptr_t image_base,
        std::size_t image_size,
        uint32_t coff_timestamp = 0u,
        WeaponTuningMemoryOps ops = {}) noexcept;

    // Binds to synthetic/test catalog pointer addresses (with optional vtable
    // verification and custom read/write fault-injection callbacks).
    vise_status_t attach_synthetic_catalog(
        uintptr_t catalog_ptr_addr,
        uintptr_t db_base_ptr_addr,
        uintptr_t expected_vtable = 0u,
        WeaponTuningMemoryOps ops = {}) noexcept;

    // Restores all active overrides back to pristine values and detaches.
    void shutdown() noexcept;

    [[nodiscard]] bool is_available() const noexcept;

    vise_status_t list_fields(
        vise_weapon_tuning_field_desc_v1* out,
        uint32_t cap,
        uint32_t* out_count) const noexcept;

    vise_status_t find_field(
        std::string_view name,
        vise_weapon_tuning_field_desc_v1* out) const noexcept;

    vise_status_t list_weapons(
        uint32_t* out_hashes,
        uint32_t cap,
        uint32_t* out_count) noexcept;

    vise_status_t get_field(
        uint32_t weapon_hash,
        vise_weapon_tuning_field_id_t field_id,
        vise_weapon_tuning_value_v1* out) noexcept;

    vise_status_t get_original_field(
        uint32_t weapon_hash,
        vise_weapon_tuning_field_id_t field_id,
        vise_weapon_tuning_value_v1* out) noexcept;

    vise_status_t set_field(
        uint64_t owner_id,
        uint32_t weapon_hash,
        vise_weapon_tuning_field_id_t field_id,
        const vise_weapon_tuning_value_v1& value,
        uint32_t flags = VISE_WEAPON_TUNING_SET_STRICT) noexcept;

    vise_status_t reset_field(
        uint64_t owner_id,
        uint32_t weapon_hash,
        vise_weapon_tuning_field_id_t field_id) noexcept;

    uint32_t clear_owner(uint64_t owner_id) noexcept;
    uint32_t reset_all() noexcept;

    vise_status_t get_stats(vise_weapon_tuning_stats_v1* out) const noexcept;

    // C-ABI bridge table accessors (size-safe copy_api for core_dll export).
    [[nodiscard]] const vise_weapon_tuning_api_v1* api() noexcept;
    [[nodiscard]] int copy_api(void* out_api, uint32_t api_size) noexcept;

private:
    struct SlotKey {
        uint32_t weapon_hash = 0u;
        uint32_t field_id = 0u;

        bool operator==(const SlotKey&) const noexcept = default;
    };

    struct SlotKeyHash {
        std::size_t operator()(const SlotKey& k) const noexcept
        {
            const uint64_t v = (static_cast<uint64_t>(k.weapon_hash) << 32u) | k.field_id;
            return static_cast<std::size_t>(v ^ (v >> 33u));
        }
    };

    struct OwnerOverride {
        uint64_t owner_id = 0u;
        uint32_t raw_bits = 0u;
    };

    struct SlotRecord {
        uintptr_t last_resolved_addr = 0u;
        uint32_t original_bits = 0u;
        std::vector<OwnerOverride> stack;
    };

    struct CatalogSnapshot {
        uintptr_t header_addr = 0u;
        uintptr_t db_base = 0u;
        uintptr_t offsets_ptr = 0u;
        uint32_t capacity = 0u;
        uint32_t count = 0u;
    };

    bool read_bytes_locked(uintptr_t addr, void* dst, std::size_t size) const noexcept;
    bool write_bytes_locked(uintptr_t addr, const void* src, std::size_t size) const noexcept;
    bool read_catalog_locked(CatalogSnapshot& out) const noexcept;
    bool find_weapon_info_locked(uint32_t weapon_hash, uintptr_t& out_info) const noexcept;
    vise_status_t resolve_field_addr_locked(
        uint32_t weapon_hash,
        const WeaponTuningFieldDescriptor& desc,
        uintptr_t& out_addr) const noexcept;
    bool read_scalar_bits_locked(uintptr_t addr, uint32_t& out_bits) const noexcept;
    bool write_scalar_bits_locked(uintptr_t addr, uint32_t bits) const noexcept;
    uint32_t reset_all_locked() noexcept;
    void init_api_table() noexcept;

    // C-ABI thunks.
    static int32_t VISE_CALL api_is_available(void* ctx) noexcept;
    static vise_status_t VISE_CALL api_list_fields(
        void* ctx, vise_weapon_tuning_field_desc_v1* out, uint32_t cap, uint32_t* out_count) noexcept;
    static vise_status_t VISE_CALL api_find_field(
        void* ctx, const char* name, vise_weapon_tuning_field_desc_v1* out) noexcept;
    static vise_status_t VISE_CALL api_list_weapons(
        void* ctx, uint32_t* out_hashes, uint32_t cap, uint32_t* out_count) noexcept;
    static vise_status_t VISE_CALL api_get_field(
        void* ctx, uint32_t weapon_hash, uint32_t field_id, vise_weapon_tuning_value_v1* out) noexcept;
    static vise_status_t VISE_CALL api_get_original_field(
        void* ctx, uint32_t weapon_hash, uint32_t field_id, vise_weapon_tuning_value_v1* out) noexcept;
    static vise_status_t VISE_CALL api_set_field(
        void* ctx, uint64_t owner_id, uint32_t weapon_hash, uint32_t field_id,
        const vise_weapon_tuning_value_v1* value, uint32_t flags) noexcept;
    static vise_status_t VISE_CALL api_reset_field(
        void* ctx, uint64_t owner_id, uint32_t weapon_hash, uint32_t field_id) noexcept;
    static uint32_t VISE_CALL api_clear_owner(void* ctx, uint64_t owner_id) noexcept;
    static uint32_t VISE_CALL api_reset_all(void* ctx) noexcept;
    static vise_status_t VISE_CALL api_stats(void* ctx, vise_weapon_tuning_stats_v1* out) noexcept;

    mutable std::mutex mutex_;
    bool attached_ = false;
    uintptr_t catalog_ptr_addr_ = 0u;
    uintptr_t db_base_ptr_addr_ = 0u;
    uintptr_t expected_vtable_ = 0u;
    WeaponTuningMemoryOps ops_{};

    std::unordered_map<SlotKey, SlotRecord, SlotKeyHash> ledger_;

    mutable std::atomic<uint32_t> weapons_discovered_{0u};
    mutable std::atomic<uint64_t> reads_{0u};
    mutable std::atomic<uint64_t> writes_{0u};
    mutable std::atomic<uint64_t> restores_{0u};
    mutable std::atomic<uint64_t> faults_{0u};

    vise_weapon_tuning_api_v1 api_{};
};

// Process-wide singleton instance.
[[nodiscard]] WeaponTuningManager& weapon_tuning() noexcept;

} // namespace vise::core

#endif // __cplusplus
