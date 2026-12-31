#pragma once

/*
 * VISE Vehicle Deformation (Crumple) & Crash-Glass / Windscreen-Ejection
 * Protection subsystem (VI 1.0.2.1).
 *
 * Clean-room MIT implementation providing:
 *  - Post-step vehicle deformation delta scaling (STEP_RVA 0x010720B0) that
 *    scales only newly added bend delta and never heals existing dents.
 *  - Bulletproof crash-glass protection (takeHit / mayBeHit / glassHit) and
 *    bulletproof windscreen ejection protection (thrown), with cooperative
 *    E9 / FF 25 chaining, RAII thread-local depth tracking under fault guards,
 *    and owner-refcounted default-off policies.
 *  - Portable pure-logic functions usable offline on Windows and Linux without
 *    a game image, plus the internal C-ABI v1 bridge table for host/Luau pull.
 */

#include <vise.h>

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

#define VISE_VEHICLE_DURABILITY_API_VERSION 1u
#define VISE_DURABILITY_RULE_ID_MAX 64u

enum {
    VISE_DURABILITY_HOOK_CRUMPLE    = 1u << 0u,
    VISE_DURABILITY_HOOK_MAY_BE_HIT = 1u << 1u,
    VISE_DURABILITY_HOOK_TAKE_HIT   = 1u << 2u,
    VISE_DURABILITY_HOOK_GLASS_HIT  = 1u << 3u,
    VISE_DURABILITY_HOOK_THROWN     = 1u << 4u
};

typedef struct vise_crumple_rule_v1 {
    uint32_t size;                        /* sizeof(vise_crumple_rule_v1) */
    float min_strength;                   /* inclusive lower strength bound (>= 0) */
    float max_strength;                   /* exclusive upper bound; 0 = unbounded */
    float dent_scale;                     /* [0, 1]; 1 = stock dent, 0 = no new dent */
    char id[VISE_DURABILITY_RULE_ID_MAX]; /* NUL-terminated 1..63 byte identifier */
} vise_crumple_rule_v1;

typedef struct vise_durability_stats_v1 {
    uint32_t size;                   /* sizeof(vise_durability_stats_v1) */
    uint32_t rules;                  /* active custom rules */
    uint32_t glass_safe_owners;      /* active owner refcount for crash-glass protection */
    uint32_t windscreen_safe_owners; /* active owner refcount for windscreen-eject protection */
    uint32_t hooks_mask;             /* VISE_DURABILITY_HOOK_* bitmask */
    uint32_t reserved0;
    uint64_t crashes;                /* crumple hook invocations */
    uint64_t dents_applied;          /* rows scaled by crumple rules */
    uint64_t dents_suppressed;       /* millionths of (wanted - kept) bend suppressed */
    uint64_t glass_hits;             /* crash glass evaluations */
    uint64_t glass_kept;             /* windows spared + bullet-mark bits restored */
    uint64_t ejections;              /* allowed ejections observed */
    uint64_t ejections_blocked;      /* ejections vetoed through bulletproof windscreen */
    uint64_t faults;                 /* guarded fault count */
    uint64_t fast_forwards;          /* zero-overhead bypass count when idle */
    uint64_t wanted_u;               /* millionths of raw newBend */
    uint64_t kept_u;                 /* millionths of post-scale newBend */
} vise_durability_stats_v1;

typedef struct vise_vehicle_durability_api_v1 {
    uint32_t size;
    uint32_t version; /* VISE_VEHICLE_DURABILITY_API_VERSION */
    void* ctx;

    int32_t (VISE_CALL* is_available)(void* ctx);

    vise_status_t (VISE_CALL* add_crumple_rule)(
        void* ctx,
        uint64_t owner_tag,
        const vise_crumple_rule_v1* rule);

    vise_status_t (VISE_CALL* remove_crumple_rule)(
        void* ctx,
        uint64_t owner_tag,
        const char* rule_id);

    uint32_t (VISE_CALL* clear_owner_rules)(
        void* ctx,
        uint64_t owner_tag);

    vise_status_t (VISE_CALL* set_vehicle_dent_scale)(
        void* ctx,
        uint64_t owner_tag,
        uint64_t guid_lo,
        uint64_t guid_hi,
        float scale);

    vise_status_t (VISE_CALL* set_glass_crash_safe)(
        void* ctx,
        uint64_t owner_tag,
        int32_t enabled);

    vise_status_t (VISE_CALL* set_windscreen_eject_safe)(
        void* ctx,
        uint64_t owner_tag,
        int32_t enabled);

    vise_status_t (VISE_CALL* stats)(
        void* ctx,
        vise_durability_stats_v1* out);
} vise_vehicle_durability_api_v1;

#ifdef __cplusplus
}
#endif

#ifdef __cplusplus

#include <vise/atomic_shared_ptr.hpp>
#include <vise/entity_pools.hpp>
#include <vise/fault_guard.hpp>
#include <vise/inline_hook.hpp>
#include <vise/near_hook.hpp>

#include <array>
#include <atomic>
#include <cstddef>
#include <cstdint>
#include <memory>
#include <mutex>
#include <optional>
#include <span>
#include <string>
#include <unordered_set>
#include <vector>

static_assert(sizeof(void*) == 8u, "vise_vehicle_durability_api_v1 is a 64-bit table");

static_assert(offsetof(vise_crumple_rule_v1, size) == 0u);
static_assert(offsetof(vise_crumple_rule_v1, min_strength) == 4u);
static_assert(offsetof(vise_crumple_rule_v1, max_strength) == 8u);
static_assert(offsetof(vise_crumple_rule_v1, dent_scale) == 12u);
static_assert(offsetof(vise_crumple_rule_v1, id) == 16u);
static_assert(sizeof(vise_crumple_rule_v1) == 80u);

static_assert(offsetof(vise_durability_stats_v1, size) == 0u);
static_assert(offsetof(vise_durability_stats_v1, rules) == 4u);
static_assert(offsetof(vise_durability_stats_v1, glass_safe_owners) == 8u);
static_assert(offsetof(vise_durability_stats_v1, windscreen_safe_owners) == 12u);
static_assert(offsetof(vise_durability_stats_v1, hooks_mask) == 16u);
static_assert(offsetof(vise_durability_stats_v1, crashes) == 24u);
static_assert(offsetof(vise_durability_stats_v1, dents_applied) == 32u);
static_assert(offsetof(vise_durability_stats_v1, dents_suppressed) == 40u);
static_assert(offsetof(vise_durability_stats_v1, glass_hits) == 48u);
static_assert(offsetof(vise_durability_stats_v1, glass_kept) == 56u);
static_assert(offsetof(vise_durability_stats_v1, ejections) == 64u);
static_assert(offsetof(vise_durability_stats_v1, ejections_blocked) == 72u);
static_assert(offsetof(vise_durability_stats_v1, faults) == 80u);
static_assert(offsetof(vise_durability_stats_v1, fast_forwards) == 88u);
static_assert(offsetof(vise_durability_stats_v1, wanted_u) == 96u);
static_assert(offsetof(vise_durability_stats_v1, kept_u) == 104u);
static_assert(sizeof(vise_durability_stats_v1) == 112u);

static_assert(offsetof(vise_vehicle_durability_api_v1, size) == 0u);
static_assert(offsetof(vise_vehicle_durability_api_v1, version) == 4u);
static_assert(offsetof(vise_vehicle_durability_api_v1, ctx) == 8u);
static_assert(offsetof(vise_vehicle_durability_api_v1, is_available) == 16u);
static_assert(offsetof(vise_vehicle_durability_api_v1, add_crumple_rule) == 24u);
static_assert(offsetof(vise_vehicle_durability_api_v1, remove_crumple_rule) == 32u);
static_assert(offsetof(vise_vehicle_durability_api_v1, clear_owner_rules) == 40u);
static_assert(offsetof(vise_vehicle_durability_api_v1, set_vehicle_dent_scale) == 48u);
static_assert(offsetof(vise_vehicle_durability_api_v1, set_glass_crash_safe) == 56u);
static_assert(offsetof(vise_vehicle_durability_api_v1, set_windscreen_eject_safe) == 64u);
static_assert(offsetof(vise_vehicle_durability_api_v1, stats) == 72u);
static_assert(sizeof(vise_vehicle_durability_api_v1) == 80u);

namespace vise::core {

// ---------------------------------------------------------------------------
// Verified VI 1.0.2.1 RVAs, patch lengths, prologues, and layout constants
// ---------------------------------------------------------------------------

// Crumple physics step hook (no cooperative chaining; exact 64-byte gate).
inline constexpr uintptr_t kCrumpleStepRva = 0x010720B0u;
inline constexpr std::size_t kCrumpleStepPatchLen = 19u;

inline constexpr std::array<uint8_t, 64> kCrumpleStepPrologue = {
    0x41u, 0x57u, 0x41u, 0x56u, 0x41u, 0x54u, 0x56u, 0x57u,
    0x53u, 0x48u, 0x83u, 0xECu, 0x58u, 0xC5u, 0xF8u, 0x29u,
    0x74u, 0x24u, 0x40u, 0x48u, 0x8Bu, 0x41u, 0x40u, 0x4Cu,
    0x8Bu, 0x49u, 0x08u, 0x48u, 0x8Bu, 0x11u, 0x4Cu, 0x8Bu,
    0x79u, 0x38u, 0x4Cu, 0x8Bu, 0x61u, 0x28u, 0x4Cu, 0x89u,
    0xC6u, 0xC5u, 0xF8u, 0x28u, 0xF1u, 0x4Cu, 0x8Du, 0x71u,
    0x48u, 0x48u, 0x8Bu, 0x38u, 0x48u, 0x8Du, 0x41u, 0x10u,
    0x4Du, 0x85u, 0xC9u, 0x4Cu, 0x0Fu, 0x44u, 0xC8u, 0x66u,
};

// Metal block header and row layout.
inline constexpr int kCrumpleMost = 40;
inline constexpr int kCrumpleFloats = 29;
inline constexpr std::size_t kCrumpleCountOffset = 0x24u;
inline constexpr std::size_t kCrumpleRowsOffset = 0x28u;
inline constexpr std::size_t kCrumpleHeaderMinSize = 0x30u;
inline constexpr std::size_t kCrumpleRowStride = 0x80u;
inline constexpr std::size_t kCrumpleRowFlagsOffset = 0x00u;
inline constexpr std::size_t kCrumpleRowSoftnessOffset = 0x04u;
inline constexpr std::size_t kCrumpleBendOffset = 0x0Cu;
inline constexpr uint8_t kCrumpleSkipFlags = 0x05u; // locked (0x01) or fading (0x04)

// Built-in softness cutoffs and delta shares (strict '<' comparisons).
inline constexpr float kCrumpleNormalSoftMax = 0.13f;
inline constexpr float kCrumpleBracedSoftMax = 0.112f;
inline constexpr float kCrumpleReinforcedShare = 0.5f;
inline constexpr float kCrumpleBracedShare = 0.25f;
inline constexpr float kCrumpleTelemetryDeltaLimit = 10.0f;

inline constexpr std::size_t kCrumpleMaxRules = 32u;
inline constexpr std::size_t kCrumpleMaxMetalOverrides = 64u;

// Crash-glass & windscreen-ejection hook sites (cooperative E9 / FF 25 chaining).
inline constexpr uintptr_t kGlassTakeHitRva = 0x00F81230u;
inline constexpr std::size_t kGlassTakeHitPatchLen = 16u;
inline constexpr std::array<uint8_t, 64> kGlassTakeHitPrologue = {
    0x41u, 0x57u, 0x41u, 0x56u, 0x41u, 0x55u, 0x41u, 0x54u,
    0x56u, 0x57u, 0x55u, 0x53u, 0x48u, 0x83u, 0xECu, 0x58u,
    0xC5u, 0xF8u, 0x29u, 0x74u, 0x24u, 0x40u, 0x8Bu, 0x41u,
    0x74u, 0x48u, 0x89u, 0xCEu, 0x48u, 0x89u, 0xC1u, 0x48u,
    0x81u, 0xE1u, 0xFFu, 0xFFu, 0x01u, 0x00u, 0x48u, 0x81u,
    0xF9u, 0xFFu, 0xFFu, 0x01u, 0x00u, 0x0Fu, 0x84u, 0x82u,
    0x04u, 0x00u, 0x00u, 0xBAu, 0x11u, 0x05u, 0x00u, 0x00u,
    0x4Cu, 0x8Du, 0x05u, 0x51u, 0xD5u, 0xC3u, 0x09u, 0xC4u,
};

inline constexpr uintptr_t kGlassMayBeHitRva = 0x00F82720u;
inline constexpr std::size_t kGlassMayBeHitPatchLen = 14u;
inline constexpr std::array<uint8_t, 64> kGlassMayBeHitPrologue = {
    0x41u, 0x56u, 0x56u, 0x57u, 0x55u, 0x53u, 0x48u, 0x83u,
    0xECu, 0x20u, 0x80u, 0x79u, 0x30u, 0x02u, 0x40u, 0xB6u,
    0x01u, 0x0Fu, 0x85u, 0x3Au, 0x01u, 0x00u, 0x00u, 0x4Cu,
    0x89u, 0xCFu, 0x89u, 0xD5u, 0x48u, 0x89u, 0xCBu, 0x45u,
    0x89u, 0xC6u, 0xE8u, 0xA9u, 0x31u, 0xEAu, 0x03u, 0x48u,
    0x85u, 0xC0u, 0x0Fu, 0x84u, 0xE8u, 0x01u, 0x00u, 0x00u,
    0x48u, 0x8Bu, 0x88u, 0xA8u, 0x01u, 0x00u, 0x00u, 0xC6u,
    0x07u, 0x00u, 0x48u, 0x85u, 0xC9u, 0x0Fu, 0x84u, 0xC9u,
};

inline constexpr uintptr_t kGlassPieceHitRva = 0x00F81CA0u;
inline constexpr std::size_t kGlassPieceHitPatchLen = 15u;
inline constexpr std::array<uint8_t, 64> kGlassPieceHitPrologue = {
    0x56u, 0x57u, 0x48u, 0x83u, 0xECu, 0x28u, 0x48u, 0x89u,
    0xCEu, 0x8Bu, 0x89u, 0xC0u, 0x00u, 0x00u, 0x00u, 0x45u,
    0x89u, 0xC1u, 0x49u, 0x89u, 0xD2u, 0x48u, 0x89u, 0xC8u,
    0x48u, 0x25u, 0xFFu, 0xFFu, 0x01u, 0x00u, 0x48u, 0x3Du,
    0xFFu, 0xFFu, 0x01u, 0x00u, 0x0Fu, 0x84u, 0x73u, 0x02u,
    0x00u, 0x00u, 0xBAu, 0x11u, 0x05u, 0x00u, 0x00u, 0x4Cu,
    0x8Du, 0x05u, 0xEAu, 0xCAu, 0xC3u, 0x09u, 0xC4u, 0xE2u,
    0x68u, 0xF7u, 0xD1u, 0x49u, 0x8Bu, 0x14u, 0xD0u, 0x48u,
};

inline constexpr uintptr_t kGlassThrownRva = 0x03854650u;
inline constexpr std::size_t kGlassThrownPatchLen = 15u;
inline constexpr std::array<uint8_t, 64> kGlassThrownPrologue = {
    0x41u, 0x57u, 0x41u, 0x56u, 0x56u, 0x57u, 0x55u, 0x53u,
    0x48u, 0x81u, 0xECu, 0xF8u, 0x00u, 0x00u, 0x00u, 0xC5u,
    0x78u, 0x29u, 0x9Cu, 0x24u, 0xE0u, 0x00u, 0x00u, 0x00u,
    0xC5u, 0x78u, 0x29u, 0x94u, 0x24u, 0xD0u, 0x00u, 0x00u,
    0x00u, 0xC5u, 0x78u, 0x29u, 0x8Cu, 0x24u, 0xC0u, 0x00u,
    0x00u, 0x00u, 0xC5u, 0x78u, 0x29u, 0x84u, 0x24u, 0xB0u,
    0x00u, 0x00u, 0x00u, 0xC5u, 0xF8u, 0x29u, 0xBCu, 0x24u,
    0xA0u, 0x00u, 0x00u, 0x00u, 0xC5u, 0xF8u, 0x29u, 0xB4u,
};

// Six verified 1.0.2.1 helper callees (16-byte prologue verification; not hooked).
inline constexpr uintptr_t kGlassHelperStateOfRva = 0x0502B780u;
inline constexpr std::array<uint8_t, 16> kGlassHelperStateOfPrologue = {
    0x89u, 0xC8u, 0x25u, 0x00u, 0x00u, 0x3Eu, 0x00u, 0x3Du,
    0x00u, 0x00u, 0x04u, 0x00u, 0x75u, 0x3Au, 0x81u, 0xE1u,
};

inline constexpr uintptr_t kGlassHelperPiecesOfRva = 0x04E258F0u;
inline constexpr std::array<uint8_t, 16> kGlassHelperPiecesOfPrologue = {
    0x56u, 0x48u, 0x83u, 0xECu, 0x20u, 0x0Fu, 0xB6u, 0x41u,
    0x30u, 0x48u, 0x89u, 0xCEu, 0x24u, 0xFEu, 0x3Cu, 0x02u,
};

inline constexpr uintptr_t kGlassHelperBoneOfRva = 0x0010A630u;
inline constexpr std::array<uint8_t, 16> kGlassHelperBoneOfPrologue = {
    0x56u, 0x57u, 0x48u, 0x83u, 0xECu, 0x28u, 0x89u, 0xD6u,
    0x48u, 0x89u, 0xCFu, 0xE8u, 0x60u, 0xDFu, 0xE3u, 0x04u,
};

inline constexpr uintptr_t kGlassHelperPiecesForRva = 0x04E25990u;
inline constexpr std::array<uint8_t, 16> kGlassHelperPiecesForPrologue = {
    0xB8u, 0x11u, 0x05u, 0x00u, 0x00u, 0x48u, 0x8Du, 0x15u,
    0x14u, 0x9Au, 0xD9u, 0x05u, 0xC4u, 0xE2u, 0x78u, 0xF7u,
};

inline constexpr uintptr_t kGlassHelperWindowPieceRva = 0x04EC0F30u;
inline constexpr std::array<uint8_t, 16> kGlassHelperWindowPiecePrologue = {
    0x56u, 0x57u, 0x48u, 0x83u, 0xECu, 0x28u, 0x66u, 0xBFu,
    0xFFu, 0xFFu, 0x83u, 0xFAu, 0xFFu, 0x74u, 0x76u, 0x48u,
};

inline constexpr uintptr_t kGlassHelperPieceGoneRva = 0x04ECA4E0u;
inline constexpr std::array<uint8_t, 16> kGlassHelperPieceGonePrologue = {
    0x56u, 0x48u, 0x83u, 0xECu, 0x20u, 0x89u, 0xD6u, 0xE8u,
    0x94u, 0x12u, 0x1Fu, 0x00u, 0x48u, 0x85u, 0xC0u, 0x74u,
};

// Glass hit record layout.
inline constexpr std::size_t kGlassHitInstigatorOffset = 0x70u;
inline constexpr std::size_t kGlassHitVehicleNumOffset = 0x74u;
inline constexpr std::size_t kGlassHitWeaponOffset = 0x90u;
inline constexpr std::size_t kGlassHitSecondaryOffset = 0xA0u;
inline constexpr std::size_t kGlassHitTertiaryOffset = 0xACu;
inline constexpr std::size_t kGlassHitRecordSize = 0xB0u;
inline constexpr uint32_t kGlassInstigatorMask = 0x0001FFFFu;
inline constexpr uint32_t kGlassInstigatorEmpty = 0x0001FFFFu;
inline constexpr uint32_t kGlassCrashWeaponSentinel = 0xFFFFFFFFu;

// Entity / vehicle / piece / cracked-glass offsets.
inline constexpr std::size_t kVehicleNumberOffset = 0x9Cu;
inline constexpr std::size_t kVehicleMinRecordSize = 0xA0u;
inline constexpr std::size_t kVehicleModelBonesPtrOffset = 0xF8u;
inline constexpr std::size_t kVehicleStateFlagsOffset = 0x254u;
inline constexpr uint32_t kVehicleBulletproofBit = 15u;

inline constexpr std::size_t kPiecesExtraOffset = 0x1A8u;
inline constexpr std::size_t kPiecesRowsOffset = 0x20u;
inline constexpr std::size_t kPiecesCountOffset = 0x34u;
inline constexpr std::size_t kPiecesRowStride = 0x70u;
inline constexpr std::size_t kPiecesRowBoneNumOffset = 0x08u;

inline constexpr int kWindowBoneWindscreen = 0x51;
inline constexpr int kWindowBoneLast = 0x5E;
inline constexpr uint16_t kGlassInvalidPieceId = 0xFFFFu;

inline constexpr std::size_t kGlassPieceFlagsOffset = 0xECu;
inline constexpr std::size_t kGlassPieceKindOffset = 0xEDu;
inline constexpr std::size_t kGlassPieceMinSize = 0xEEu;
inline constexpr uint8_t kGlassFlagCrashed = 0x20u;
inline constexpr uint8_t kGlassFlagClosing = 0x80u;
inline constexpr uint8_t kGlassKindUnbreakable = 0x01u;
inline constexpr uint32_t kGlassFltMaxBits = 0x7F7FFFFFu;

inline constexpr std::size_t kGlassMaxVehicleOverrides = 256u;

// ---------------------------------------------------------------------------
// Portable pure-logic crumple scaling
// ---------------------------------------------------------------------------

struct CrumpleRule {
    float min_strength = 0.0f; // inclusive
    float max_strength = 0.0f; // exclusive; 0 means no upper bound
    float dent_scale = 1.0f;   // [0, 1]; 1 = full new delta, 0 = none
};

struct CrumpleRowView {
    float soft = 0.0f;
    uint8_t flags = 0u;
    float before[kCrumpleFloats]{};
    float now[kCrumpleFloats]{};
};

struct CrumpleStepView {
    int count = 0;
    CrumpleRowView* rows = nullptr;
    const CrumpleRule* rules = nullptr;
    int rule_count = 0;
    float metal_scale = 1.0f;
    bool metal_scale_set = false;
    bool use_builtin_grades = false;
};

struct CrumpleStepResult {
    int scaled_rows = 0;
    int skipped_locked = 0;
    int skipped_no_rule = 0;
    int non_finite_kept = 0;
    double wanted = 0.0;
    double kept = 0.0;
};

// Scales only newly added dent deltas in rows[i].now in place.
// Never heals existing dents and never writes non-finite values.
[[nodiscard]] CrumpleStepResult apply_crumple_step_scaling(CrumpleStepView& step) noexcept;

// Portable raw-buffer crumple step driver used by offline tests and live hooks.
// Reads metal+0x24 (count) and metal+0x28 (rows) via std::memcpy, skips
// snapshotting bend floats when zero rows are eligible, invokes original_step
// once, and writes back scaled deltas via std::memcpy.
struct CrumpleRawStepCallbacks {
    void (*original_step)(uint8_t* metal, float dt, void* corners, void* user) = nullptr;
    void (*on_snapshot)(int row_count, void* user) noexcept = nullptr;
    bool (*read_bytes)(const void* src, void* dst, std::size_t len, void* user) noexcept = nullptr;
    bool (*write_bytes)(void* dst, const void* src, std::size_t len, void* user) noexcept = nullptr;
};

struct CrumpleRawStepOutcome {
    CrumpleStepResult scaling{};
    bool rejected = false;
    bool faulted = false;
    bool fast_forwarded = false;
    bool snapshotted = false;
};

[[nodiscard]] CrumpleRawStepOutcome run_crumple_step_on_buffer(
    uint8_t* metal,
    float dt,
    void* corners,
    const CrumpleRule* rules,
    int rule_count,
    bool use_builtin_grades,
    float metal_scale,
    bool metal_scale_set,
    const CrumpleRawStepCallbacks& callbacks,
    void* user) noexcept;

// ---------------------------------------------------------------------------
// Portable crash-glass & windscreen-ejection predicates, RAII scope, dispatch
// ---------------------------------------------------------------------------

// Returns true iff hit is at least 0xB0 bytes and matches the crash sentinel:
// (u32(+0x70) & 0x1FFFF) == 0x1FFFF, u32(+0x90) == 0xFFFFFFFF,
// u32(+0xA0) == 0, u32(+0xAC) == 0.
[[nodiscard]] bool is_crash_glass_hit(const uint8_t* hit, std::size_t len) noexcept;

// Returns true iff all three floats at pos match exact IEEE-754 FLT_MAX bits.
[[nodiscard]] bool is_whole_window_hit_pos(const float* pos) noexcept;

// Returns true iff bit 15 of the vehicle state word at state+0x254 is set.
[[nodiscard]] constexpr bool is_vehicle_state_bulletproof(uint32_t state_flags_254) noexcept
{
    return ((state_flags_254 >> kVehicleBulletproofBit) & 1u) != 0u;
}

// Returns true iff window_id lies in [0x51, 0x5E] inclusive.
[[nodiscard]] constexpr bool is_window_bone_id(int window_id) noexcept
{
    return window_id >= kWindowBoneWindscreen && window_id <= kWindowBoneLast;
}

// Current thread-local crash-glass nesting depth.
[[nodiscard]] uint32_t current_crash_glass_depth() noexcept;

// RAII guard incrementing/decrementing the thread-local crash-glass depth.
// Construct outside invoke_guarded so faults always unwind the depth cleanly.
class CrashGlassDepthScope {
public:
    CrashGlassDepthScope() noexcept;
    ~CrashGlassDepthScope() noexcept;
    CrashGlassDepthScope(const CrashGlassDepthScope&) = delete;
    CrashGlassDepthScope& operator=(const CrashGlassDepthScope&) = delete;
};

struct GlassPolicyOverride {
    EntityPoolHandle guid{};
    uintptr_t vehicle_ptr = 0u;
    uint32_t vehicle_number = 0u;
    std::optional<bool> crash_glass_immune;
    std::optional<bool> windscreen_eject_immune;
};

struct GlassPolicySnapshot {
    bool global_crash_glass = false;
    bool global_windscreen_eject = false;
    bool any_crash_override = false;
    bool any_eject_override = false;
    std::vector<GlassPolicyOverride> overrides;

    [[nodiscard]] bool wants_crash_glass(uintptr_t vehicle_ptr,
                                         uint32_t vehicle_number) const noexcept;
    [[nodiscard]] bool wants_windscreen_eject(uintptr_t vehicle_ptr,
                                              uint32_t vehicle_number) const noexcept;
};

struct GlassHooks {
    void (*take_hit)(uint8_t* hit, void* user) = nullptr;
    uint32_t (*may_be_hit)(uint8_t* car, int piece, uint32_t even_open,
                           uint8_t* open, void* user) = nullptr;
    uint32_t (*glass_hit)(uint8_t* piece, const float* pos, uint32_t close_by,
                          void* user) = nullptr;
    uint32_t (*thrown)(uint8_t* person, uint8_t* car, void* hit,
                       float force, float limit, uint32_t always, void* user) = nullptr;
    bool (*bulletproof)(uint32_t car_number, void* user) = nullptr;
    bool (*has_windscreen)(uint32_t car_number, void* user) = nullptr;
    bool (*is_window)(uint8_t* car, int16_t piece, void* user) = nullptr;
    bool (*readable)(const void* ptr, std::size_t bytes, void* user) noexcept = nullptr;
    bool (*read_bytes)(const void* ptr, void* dst, std::size_t bytes, void* user) noexcept = nullptr;
    bool (*write_byte)(uint8_t* ptr, uint8_t value, void* user) noexcept = nullptr;
    FaultReport (*invoke_guarded_fn)(GuardedFn fn, void* arg) noexcept = nullptr;
};

struct GlassRuntimeState {
    AtomicSharedPtr<const GlassPolicySnapshot> policy;
    std::atomic<bool> any_policy_active{false};
    std::atomic<bool> shutting_down{false};
    std::atomic<bool> take_hit_disabled{false};
    std::atomic<bool> may_be_hit_disabled{false};
    std::atomic<bool> glass_hit_disabled{false};
    std::atomic<bool> thrown_disabled{false};
    std::atomic<uint64_t> glass_hits{0u};
    std::atomic<uint64_t> windows_spared{0u};
    std::atomic<uint64_t> marks_restored{0u};
    std::atomic<uint64_t> ejections_allowed{0u};
    std::atomic<uint64_t> ejections_blocked{0u};
    std::atomic<uint64_t> faults{0u};
    void (*on_fault)(const char* stage, const void* target,
                     const FaultReport& report) noexcept = nullptr;

    GlassRuntimeState();
};

void glass_dispatch_take_hit(GlassRuntimeState& rt,
                             const GlassHooks& hooks,
                             void* user,
                             uint8_t* hit) noexcept;

[[nodiscard]] uint32_t glass_dispatch_may_be_hit(GlassRuntimeState& rt,
                                                 const GlassHooks& hooks,
                                                 void* user,
                                                 uint8_t* car,
                                                 int piece,
                                                 uint32_t even_open,
                                                 uint8_t* open) noexcept;

[[nodiscard]] uint32_t glass_dispatch_piece_hit(GlassRuntimeState& rt,
                                                const GlassHooks& hooks,
                                                void* user,
                                                uint8_t* piece,
                                                const float* pos,
                                                uint32_t close_by) noexcept;

[[nodiscard]] uint32_t glass_dispatch_thrown(GlassRuntimeState& rt,
                                             const GlassHooks& hooks,
                                             void* user,
                                             uint8_t* person,
                                             uint8_t* car,
                                             void* hit,
                                             float force,
                                             float limit,
                                             uint32_t always) noexcept;

// ---------------------------------------------------------------------------
// Cooperative E9 / FF 25 chaining planner & Windows x64 hook wrapper
// ---------------------------------------------------------------------------

enum class GlassChainMode : uint8_t {
    refuse = 0u,
    stock = 1u,
    cave_rel32 = 2u,     // foreign 5-byte E9 -> patch only 5 bytes to near cave
    cave_indirect6 = 3u, // foreign 6-byte FF 25 [rip+disp32] -> patch only 6 bytes to near slot
    replace_abs14 = 4u,  // foreign 14-byte FF 25 [rip+0] <u64> -> replace 14-byte jump
};

struct GlassChainPlan {
    GlassChainMode mode = GlassChainMode::refuse;
    std::size_t patch_len = 0u;
    std::size_t steal_len = 0u;
    std::uintptr_t successor = 0u;
};

[[nodiscard]] GlassChainPlan plan_glass_hook_site(
    std::uintptr_t site,
    std::uintptr_t detour,
    std::span<const uint8_t> stock_signature,
    std::size_t stock_patch_len,
    HookCodeReader read,
    void* read_user,
    std::uintptr_t image_base = 0u,
    std::size_t image_size = 0u) noexcept;

class GlassChainedHook {
public:
    GlassChainedHook() noexcept = default;
    ~GlassChainedHook() noexcept;

    GlassChainedHook(const GlassChainedHook&) = delete;
    GlassChainedHook& operator=(const GlassChainedHook&) = delete;

    bool install(void* target,
                 void* detour,
                 std::span<const uint8_t> stock_signature,
                 std::size_t stock_patch_len,
                 std::uintptr_t image_base,
                 std::size_t image_size,
                 std::string* out_error = nullptr,
                 std::atomic<void*>* out_trampoline = nullptr);

    bool uninstall_keep_trampoline() noexcept;

    [[nodiscard]] bool installed() const noexcept { return installed_; }
    [[nodiscard]] void* trampoline() const noexcept { return trampoline_; }
    [[nodiscard]] GlassChainMode mode() const noexcept { return mode_; }

private:
    InlineHook stock_hook_{};
    void* target_ = nullptr;
    void* trampoline_ = nullptr;
    GlassChainMode mode_ = GlassChainMode::refuse;
    std::size_t patch_len_ = 0u;
#if VISE_NEAR_HOOK_WIN64
    std::array<uint8_t, 16> original_bytes_{};
    std::array<uint8_t, 16> patched_bytes_{};
#endif
    bool installed_ = false;
};

// ---------------------------------------------------------------------------
// Process-wide vehicle durability manager & C-ABI bridge
// ---------------------------------------------------------------------------

struct VehicleResolverCallbacks {
    uintptr_t (*resolve_vehicle_guid)(const EntityPoolHandle* guid, void* user) = nullptr;
    bool (*read_bytes)(uintptr_t addr, void* dst, std::size_t size, void* user) noexcept = nullptr;
    void* user = nullptr;
};

class VehicleDurabilityManager {
public:
    VehicleDurabilityManager();
    ~VehicleDurabilityManager();

    VehicleDurabilityManager(const VehicleDurabilityManager&) = delete;
    VehicleDurabilityManager& operator=(const VehicleDurabilityManager&) = delete;

    // Binds to a 1.0.2.1 game image. Verifies helper prologues without patching
    // any site yet; hooks install lazily on the first policy opt-in.
    bool attach_game_image(uintptr_t image_base,
                           std::size_t image_size,
                           void (*on_fault)(const char* stage, const void* target,
                                            const FaultReport& report) noexcept = nullptr,
                           std::string* out_error = nullptr);

    // Optional resolver override for offline tests or host-supplied resolvers.
    void set_vehicle_resolver(const VehicleResolverCallbacks& resolver) noexcept;

    // Shuts down hooks in safe order (pass-through -> takeHit -> mayBeHit ->
    // glassHit -> thrown -> crumple) keeping trampolines mapped.
    void shutdown() noexcept;

    // True iff attached to a verified 1.0.2.1 image with both crumple and glass
    // verification intact (never true offline or after shutdown).
    [[nodiscard]] bool is_available() const noexcept;
    [[nodiscard]] uint32_t hooks_mask() const noexcept;

    // Built-in softness grades (0.13f -> 0.5x, 0.112f -> 0.25x). Default off.
    bool set_builtin_crumple_enabled(bool enabled, std::string* out_error = nullptr);
    [[nodiscard]] bool builtin_crumple_enabled() const noexcept;

    // Owner-scoped custom crumple rules.
    [[nodiscard]] vise_status_t add_crumple_rule(uint64_t owner_tag,
                                                 const vise_crumple_rule_v1& rule,
                                                 std::string* out_error = nullptr);
    [[nodiscard]] vise_status_t remove_crumple_rule(uint64_t owner_tag,
                                                    const char* rule_id) noexcept;
    [[nodiscard]] uint32_t clear_owner_rules(uint64_t owner_tag) noexcept;

    // Per-metal pointer override (scale == 1.0f clears the override).
    [[nodiscard]] vise_status_t set_metal_dent_scale(void* metal, float scale) noexcept;
    void clear_metal_dent_scales() noexcept;

    // Owner-refcounted global toggles (default off; repeat calls idempotent).
    [[nodiscard]] vise_status_t set_glass_crash_safe(uint64_t owner_tag,
                                                     bool enabled,
                                                     std::string* out_error = nullptr);
    [[nodiscard]] vise_status_t set_windscreen_eject_safe(uint64_t owner_tag,
                                                          bool enabled,
                                                          std::string* out_error = nullptr);

    // Releases an owner's crumple rules and both glass/windscreen refcounts.
    void release_owner(uint64_t owner_tag) noexcept;

    // Per-vehicle crash-glass and windscreen-ejection overrides.
    // std::nullopt removes the override. Zero GUID returns false.
    [[nodiscard]] bool set_crash_glass_immune(EntityPoolHandle veh,
                                              std::optional<bool> immune) noexcept;
    [[nodiscard]] bool set_windscreen_eject_immune(EntityPoolHandle veh,
                                                   std::optional<bool> immune) noexcept;

    // Re-resolves cached GUIDs and drops stale or reused entries.
    void prune_stale_vehicle_overrides() noexcept;

    // Copies current telemetry counters into out.
    [[nodiscard]] vise_status_t get_stats(vise_durability_stats_v1& out) const noexcept;

    // Builds the internal C-ABI v1 table pointing at this manager.
    [[nodiscard]] vise_vehicle_durability_api_v1 api() noexcept;

    // Size-safe copy matching vise_core_get_gameui_api semantics.
    [[nodiscard]] int copy_api(void* out_api, uint32_t api_size) noexcept;

    // Accessor for tests inspecting glass runtime state.
    [[nodiscard]] const GlassRuntimeState& glass_state() const noexcept { return glass_; }

    // Internal live detour entry points (invoked by static Win64 thunks).
    void on_live_crumple_step(uint8_t* metal, float dt, void* corners) noexcept;
    void on_live_take_hit(uint8_t* hit) noexcept;
    [[nodiscard]] uint32_t on_live_may_be_hit(uint8_t* car, int piece,
                                              uint32_t even_open, uint8_t* open) noexcept;
    [[nodiscard]] uint32_t on_live_glass_hit(uint8_t* piece, const float* pos,
                                             uint32_t close_by) noexcept;
    [[nodiscard]] uint32_t on_live_thrown(uint8_t* person, uint8_t* car, void* hit,
                                          float force, float limit, uint32_t always) noexcept;

private:
    struct OwnedCrumpleRule {
        uint64_t owner_tag = 0u;
        std::string id;
        CrumpleRule rule{};
    };

    struct MetalOverrideSlot {
        void* metal = nullptr;
        float scale = 1.0f;
    };

    bool ensure_crumple_hook_locked(std::string* out_error);
    void maybe_uninstall_crumple_hook_locked() noexcept;
    bool ensure_glass_hooks_locked(std::string* out_error);
    void publish_crumple_state_locked() noexcept;
    void publish_glass_policy_locked();
    bool resolve_vehicle_entry_locked(EntityPoolHandle veh,
                                      uintptr_t& out_ptr,
                                      uint32_t& out_number) const noexcept;
    void prune_stale_overrides_locked() noexcept;
    bool has_live_crumple_work_locked() const noexcept;
#if VISE_NEAR_HOOK_WIN64 || defined(PENGVIN_NATIVE)
    GlassHooks make_live_glass_hooks() const noexcept;
#endif

    mutable std::mutex mutex_;

    // Game image binding & verified helper pointers.
#if VISE_NEAR_HOOK_WIN64 || defined(PENGVIN_NATIVE)
    uintptr_t image_base_ = 0u;
    std::size_t image_size_ = 0u;
#endif
    bool image_attached_ = false;
    bool crumple_site_verified_ = false;
    bool glass_helpers_verified_ = false;
    bool glass_sites_verified_ = false;

#if VISE_NEAR_HOOK_WIN64 || defined(PENGVIN_NATIVE)
    void* helper_state_of_ = nullptr;
    void* helper_pieces_of_ = nullptr;
    void* helper_bone_of_ = nullptr;
    void* helper_pieces_for_ = nullptr;
    void* helper_window_piece_ = nullptr;
    void* helper_piece_gone_ = nullptr;
    void* helper_resolve_vehicle_ = nullptr;
    void* helper_resolve_guid_ = nullptr;
#endif

    VehicleResolverCallbacks resolver_{};

    // Hook instances and published trampolines.
    InlineHook crumple_hook_{};
#if defined(PENGVIN_NATIVE)
    void* crumple_site_ = nullptr;
    bool crumple_installed_ = false;
#endif
    GlassChainedHook may_be_hit_hook_{};
    GlassChainedHook take_hit_hook_{};
    GlassChainedHook glass_hit_hook_{};
    GlassChainedHook thrown_hook_{};

#if VISE_NEAR_HOOK_WIN64 || defined(PENGVIN_NATIVE)
    std::atomic<void*> crumple_original_{nullptr};
    std::atomic<void*> may_be_hit_original_{nullptr};
    std::atomic<void*> take_hit_original_{nullptr};
    std::atomic<void*> glass_hit_original_{nullptr};
    std::atomic<void*> thrown_original_{nullptr};
#endif

    std::atomic<uint32_t> hooks_mask_{0u};
    std::atomic<uint32_t> in_flight_{0u};
    std::atomic<bool> shutting_down_{false};

    // Crumple rule & metal-override state (lock-free seqlock snapshot for tick).
    std::vector<OwnedCrumpleRule> owned_rules_;
    bool builtin_crumple_enabled_ = false;

    std::atomic<bool> crumple_active_{false};
    std::atomic<bool> crumple_builtin_atomic_{false};
    std::atomic<uint32_t> crumple_rule_seq_{0u};
    std::array<CrumpleRule, kCrumpleMaxRules> published_rules_{};
    uint32_t published_rule_count_ = 0u;

    std::atomic<uint32_t> metal_override_seq_{0u};
    std::atomic<uint32_t> metal_override_count_{0u};
    std::array<MetalOverrideSlot, kCrumpleMaxMetalOverrides> metal_overrides_{};

    // Crumple telemetry counters (relaxed atomics, no locks on tick).
    std::atomic<uint64_t> crumple_calls_{0u};
    std::atomic<uint64_t> crumple_fast_forwards_{0u};
    std::atomic<uint64_t> crumple_faults_{0u};
#if VISE_NEAR_HOOK_WIN64 || defined(PENGVIN_NATIVE)
    std::atomic<uint64_t> crumple_rejected_{0u};
    std::atomic<uint64_t> crumple_locked_skips_{0u};
#endif
    std::atomic<uint64_t> crumple_scaled_rows_{0u};
    std::atomic<uint64_t> crumple_wanted_u_{0u};
    std::atomic<uint64_t> crumple_kept_u_{0u};
    std::atomic<uint64_t> crumple_suppressed_u_{0u};

    // Crash-glass & windscreen-ejection policy owners and per-vehicle overrides.
    std::unordered_set<uint64_t> glass_safe_owners_;
    std::unordered_set<uint64_t> windscreen_safe_owners_;
    std::vector<GlassPolicyOverride> vehicle_overrides_;
    GlassRuntimeState glass_{};
};

// Process-wide singleton instance.
[[nodiscard]] VehicleDurabilityManager& vehicle_durability() noexcept;

} // namespace vise::core

#endif // __cplusplus
