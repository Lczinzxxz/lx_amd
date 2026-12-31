#pragma once

// VISE Live CTimeCycle / Atmosphere & Visual Modifier Engine (VI 1.0.2.1).
//
// Clean-room MIT implementation verified directly against
// game_scarlett_master.exe (1.0.2.1, ImageBase=0x140000000,
// SizeOfImage=0x0B06D000, TimeDateStamp=0x6AF783D4):
//
// 1. Live CTimeCycle / tcManager Introspection (`g_timeCycle` @ RVA 0x0AB468C0):
//    - Loaded modifier pointer table (`+0x70` ptr, `+0x78` u16 count) and
//      sorted JOAAT32 binary map (`+0x88` ptr, `+0x90` u16 count, stride 0x10)
//      with alias remap table (`+0x48` 4x{from,to}, `+0x68` i32 count).
//    - Live active frame modifier queues (`+0x16A0` main pass, `+0x16B0` extra
//      pass, stride 0x18: {tcModifier*, f32 strength, i32 priority, ...}).
//    - Script & transition modifier globals (`+0x5244`..`+0x5258`:
//      m_scriptModifierIndex, m_scriptModifierStrength,
//      m_transitionModifierIndex, m_transitionStartStrength,
//      m_transitionRate, m_transitioningOut) plus interior blend (`+0x554C`)
//      and global modifier scale (`+0x5560`).
//    - All 1,407 evaluated frame variables (`+0x2480`, RVA 0x0AB48D40), static
//      tcVarInfo metadata table (RVA 0x065D9A20, runtime ptr RVA 0x0AB7ED20,
//      stride 0x18), and sorted JOAAT32 var-name map (RVA 0x0764B2C8 /
//      0x0764B2D0).
//
// 2. Non-Conflicting Live Frame Hook (`CTimeCycle::ApplyQueuedModifiersAndClear`
//    @ RVA 0x00494CA0, tail-called exclusively from `CTimeCycle::Update`
//    @ 0x052A9590 -> 0x052A9763; does NOT collide with timecycle_vars' NearHook
//    on 0x052A9590):
//    - Pre-apply: captures the active game modifier stack before clearing,
//      advances smooth fade transitions using g_frameTime (RVA 0x0ABBEF4C),
//      and pushes VISE's multi-owner modifier layers into RAGE's native stack
//      via verified `PushActiveModifier` (RVA 0x052A9890).
//    - Game apply: invokes the original `0x00494CA0` (passes 0 & 1 + clear).
//    - Post-apply: captures post-modifier game variable values and composites
//      VISE's multi-owner priority/blend variable overrides (replace, add,
//      multiply, min, max with smooth alpha transitions) into `g_tc+0x2480`.
//    - Automatic rollback: clearing an owner (`clear_owner(owner_tag)`) or
//      shutting down restores stock atmosphere on the very next frame.
//
// 3. Declarative Graphics Presets (`mods/timecycle/*.timecycle.json` and
//    one-folder VISE package `"timecycle"` manifests) with strict schema
//    validation and versioned size-safe C ABI `vise_timecycle_api_v1`.

#include <vise.h>

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

#define VISE_TIMECYCLE_API_VERSION 1u
#define VISE_TIMECYCLE_ID_MAX      64u

enum {
    VISE_TC_BLEND_REPLACE  = 0u, /* lerp(cur, value, alpha) */
    VISE_TC_BLEND_ADD      = 1u, /* cur + value * alpha */
    VISE_TC_BLEND_MULTIPLY = 2u, /* cur * lerp(1.0f, value, alpha) */
    VISE_TC_BLEND_MIN      = 3u, /* lerp(cur, min(cur, value), alpha) */
    VISE_TC_BLEND_MAX      = 4u  /* lerp(cur, max(cur, value), alpha) */
};

typedef struct vise_timecycle_modifier_info_v1 {
    uint32_t size;           /* sizeof(vise_timecycle_modifier_info_v1) */
    uint32_t name_hash;      /* JOAAT32 modifier hash ([mod+0x38]) */
    int32_t  index;          /* index in g_tc+0x70 table, or -1 */
    uint32_t var_count;      /* [mod+0x04] */
    uint32_t flags;          /* [mod+0x48] */
    int32_t  priority;       /* [mod+0x50] */
    int32_t  curve_index;    /* [mod+0x54] (-1 if none) */
    float    strength_scale; /* [mod+0x58] */
    uint16_t child_count;    /* [mod+0x30] */
    uint16_t reserved0;
    uint32_t reserved1;
} vise_timecycle_modifier_info_v1;

typedef struct vise_timecycle_active_entry_v1 {
    uint32_t size;           /* sizeof(vise_timecycle_active_entry_v1) */
    uint32_t name_hash;      /* JOAAT32 modifier hash */
    int32_t  modifier_index; /* index in g_tc+0x70, or -1 */
    float    strength;       /* pushed strength for this frame */
    int32_t  priority;       /* RAGE priority bucket */
    uint32_t flags;          /* tcModifier flags ([mod+0x48]) */
    uint8_t  pass;           /* 0 = extra pass (g_tc+0x16B0), 1 = main pass (g_tc+0x16A0) */
    uint8_t  is_vise_layer;  /* 1 if pushed by VISE, 0 if native game */
    uint16_t reserved0;
    uint32_t reserved1;
} vise_timecycle_active_entry_v1;

typedef struct vise_timecycle_script_state_v1 {
    uint32_t size;                      /* sizeof(vise_timecycle_script_state_v1) */
    int32_t  script_modifier_index;     /* g_tc+0x5244 (-1 = none) */
    uint32_t script_modifier_hash;      /* resolved from g_tc+0x70[index]->name_hash, or 0 */
    float    script_modifier_strength;  /* g_tc+0x5248 */
    int32_t  transition_modifier_index; /* g_tc+0x524C (-1 = none) */
    uint32_t transition_modifier_hash;  /* resolved from g_tc+0x70[index]->name_hash, or 0 */
    float    transition_strength;       /* g_tc+0x5250 */
    float    transition_rate;           /* g_tc+0x5254 */
    uint8_t  transitioning_out;         /* g_tc+0x5258 */
    uint8_t  reserved0[3];
    float    interior_blend;            /* g_tc+0x554C */
    float    global_modifier_scale;     /* g_tc+0x5560 */
    uint32_t reserved1;
} vise_timecycle_script_state_v1;

typedef struct vise_timecycle_var_info_v1 {
    uint32_t size;            /* sizeof(vise_timecycle_var_info_v1) */
    uint32_t name_hash;       /* JOAAT32 variable hash */
    uint32_t index;           /* slot in g_tc+0x2480 [0..1406] */
    uint32_t blend_type;      /* RAGE tcVarInfo blend type (1..6) */
    float    default_value;   /* tcVarInfo default value */
    float    game_value;      /* post-modifier value before VISE overrides */
    float    effective_value; /* current value in frame array after VISE overrides */
    uint8_t  overridden;      /* 1 if at least one VISE override applies */
    uint8_t  reserved0[3];
} vise_timecycle_var_info_v1;

typedef struct vise_timecycle_modifier_push_v1 {
    uint32_t    size;                        /* sizeof(vise_timecycle_modifier_push_v1) */
    uint32_t    modifier_hash;               /* JOAAT32 hash, or 0 to hash modifier_name */
    float       strength;                    /* [0.0, 10.0], typically [0.0, 1.0] */
    float       fade_seconds;                /* >= 0.0; 0 = immediate */
    int32_t     priority;                    /* -1 = modifier's built-in priority */
    int32_t     layer_order;                 /* relative VISE ordering */
    char        id[VISE_TIMECYCLE_ID_MAX];   /* 1..63 byte per-owner layer id */
    const char* modifier_name;               /* optional UTF-8 modifier name when hash == 0 */
} vise_timecycle_modifier_push_v1;

typedef struct vise_timecycle_var_override_v1 {
    uint32_t    size;                        /* sizeof(vise_timecycle_var_override_v1) */
    uint32_t    var_hash;                    /* JOAAT32 hash, or 0 to resolve var_name */
    float       value;                       /* finite target float */
    float       alpha;                       /* [0.0, 1.0] blend factor */
    float       fade_seconds;                /* >= 0.0; 0 = immediate */
    uint32_t    blend_mode;                  /* VISE_TC_BLEND_* */
    int32_t     priority;                    /* ascending resolution order; higher wins */
    uint32_t    reserved0;
    char        id[VISE_TIMECYCLE_ID_MAX];   /* 1..63 byte per-owner override/preset id */
    const char* var_name;                    /* optional UTF-8 variable name or friendly alias */
} vise_timecycle_var_override_v1;

typedef struct vise_timecycle_stats_v1 {
    uint32_t size;                  /* sizeof(vise_timecycle_stats_v1) */
    uint32_t loaded_modifiers;      /* live count in g_tc+0x78 */
    uint32_t loaded_vars;           /* live count in g_tcVarNameMap */
    uint32_t active_game_modifiers; /* game entries seen on last frame */
    uint32_t active_vise_modifiers; /* active/fading VISE modifier layers */
    uint32_t active_var_overrides;  /* active/fading VISE variable overrides */
    uint32_t declarative_presets;   /* loaded owner-0 declarative presets */
    uint32_t hook_installed;        /* 1 when 0x00494CA0 NearHook is armed */
    uint64_t frames_processed;      /* total frame cycles observed */
    uint64_t modifiers_pushed;      /* cumulative VISE PushActiveModifier calls */
    uint64_t var_writes;            /* cumulative frame variable writes */
    uint64_t faults;                /* guarded fault count */
} vise_timecycle_stats_v1;

typedef struct vise_timecycle_api_v1 {
    uint32_t size;    /* sizeof(vise_timecycle_api_v1) */
    uint32_t version; /* VISE_TIMECYCLE_API_VERSION */
    void*    ctx;

    /* Non-zero when attached to a verified 1.0.2.1 image (or synthetic test host). */
    int32_t (VISE_CALL* is_available)(void* ctx);

    /* Writes a short stable NUL-terminated status string ("ready", "armed",
       "offline", "prologue_mismatch", "faulted", "shutdown"). */
    vise_status_t (VISE_CALL* status)(void* ctx, char* out_buf, uint32_t buf_cap);

    /* Reads current VI script/transition modifier globals from g_timeCycle. */
    vise_status_t (VISE_CALL* get_script_state)(
        void* ctx,
        vise_timecycle_script_state_v1* out);

    /* Looks up a loaded modifier by JOAAT32 hash or UTF-8 name (honors g_tc+0x48 aliases). */
    vise_status_t (VISE_CALL* find_modifier)(
        void* ctx,
        uint32_t name_hash,
        const char* name_or_null,
        vise_timecycle_modifier_info_v1* out);

    /* Copies up to cap loaded modifiers from g_tc+0x70 into out[0..*out_count). */
    vise_status_t (VISE_CALL* list_modifiers)(
        void* ctx,
        vise_timecycle_modifier_info_v1* out,
        uint32_t cap,
        uint32_t* out_count);

    /* Copies the most recent active frame modifier stack snapshot (native + VISE). */
    vise_status_t (VISE_CALL* list_active_modifiers)(
        void* ctx,
        vise_timecycle_active_entry_v1* out,
        uint32_t cap,
        uint32_t* out_count);

    /* Resolves a timecycle variable by JOAAT32 hash, exact RAGE name, or friendly alias. */
    vise_status_t (VISE_CALL* get_var)(
        void* ctx,
        uint32_t var_hash,
        const char* name_or_null,
        vise_timecycle_var_info_v1* out);

    /* Pushes or updates a per-owner layered modifier (lazily arms hook on live image). */
    vise_status_t (VISE_CALL* push_modifier)(
        void* ctx,
        uint64_t owner_tag,
        const vise_timecycle_modifier_push_v1* req);

    /* Removes (or fades out over fade_out_seconds) one owner modifier layer by id. */
    vise_status_t (VISE_CALL* remove_modifier)(
        void* ctx,
        uint64_t owner_tag,
        const char* id,
        float fade_out_seconds);

    /* Sets or updates a per-owner layered variable override (lazily arms hook). */
    vise_status_t (VISE_CALL* set_var_override)(
        void* ctx,
        uint64_t owner_tag,
        const vise_timecycle_var_override_v1* req);

    /* Removes (or fades out) a variable override matching (owner_tag, id, var).
       When var_hash == 0 and var_name_or_null == NULL, removes all vars in layer `id`. */
    vise_status_t (VISE_CALL* remove_var_override)(
        void* ctx,
        uint64_t owner_tag,
        const char* id,
        uint32_t var_hash,
        const char* var_name_or_null,
        float fade_out_seconds);

    /* Parses and activates a declarative *.timecycle.json preset for owner_tag.
       fade_seconds < 0 uses the preset's own fade_in value. */
    vise_status_t (VISE_CALL* apply_preset_json)(
        void* ctx,
        uint64_t owner_tag,
        const char* json_utf8,
        uint32_t json_len,
        float fade_seconds,
        char* out_error,
        uint32_t error_cap);

    /* Immediately clears all modifier layers & variable overrides owned by owner_tag.
       Returns total entries removed. */
    uint32_t (VISE_CALL* clear_owner)(void* ctx, uint64_t owner_tag);

    /* Copies live engine telemetry into out. */
    vise_status_t (VISE_CALL* stats)(void* ctx, vise_timecycle_stats_v1* out);
} vise_timecycle_api_v1;

#ifdef __cplusplus
}
#endif

#ifdef __cplusplus

#include <vise/fault_guard.hpp>
#include <vise/near_hook.hpp>

#include <array>
#include <atomic>
#include <cstddef>
#include <cstdint>
#include <filesystem>
#include <mutex>
#include <optional>
#include <span>
#include <string>
#include <string_view>
#include <vector>

static_assert(sizeof(void*) == 8u, "vise_timecycle_api_v1 is a 64-bit table");

static_assert(offsetof(vise_timecycle_modifier_info_v1, size) == 0u);
static_assert(offsetof(vise_timecycle_modifier_info_v1, name_hash) == 4u);
static_assert(offsetof(vise_timecycle_modifier_info_v1, index) == 8u);
static_assert(offsetof(vise_timecycle_modifier_info_v1, var_count) == 12u);
static_assert(offsetof(vise_timecycle_modifier_info_v1, flags) == 16u);
static_assert(offsetof(vise_timecycle_modifier_info_v1, priority) == 20u);
static_assert(offsetof(vise_timecycle_modifier_info_v1, curve_index) == 24u);
static_assert(offsetof(vise_timecycle_modifier_info_v1, strength_scale) == 28u);
static_assert(offsetof(vise_timecycle_modifier_info_v1, child_count) == 32u);
static_assert(sizeof(vise_timecycle_modifier_info_v1) == 40u);

static_assert(offsetof(vise_timecycle_active_entry_v1, size) == 0u);
static_assert(offsetof(vise_timecycle_active_entry_v1, name_hash) == 4u);
static_assert(offsetof(vise_timecycle_active_entry_v1, modifier_index) == 8u);
static_assert(offsetof(vise_timecycle_active_entry_v1, strength) == 12u);
static_assert(offsetof(vise_timecycle_active_entry_v1, priority) == 16u);
static_assert(offsetof(vise_timecycle_active_entry_v1, flags) == 20u);
static_assert(offsetof(vise_timecycle_active_entry_v1, pass) == 24u);
static_assert(offsetof(vise_timecycle_active_entry_v1, is_vise_layer) == 25u);
static_assert(sizeof(vise_timecycle_active_entry_v1) == 32u);

static_assert(offsetof(vise_timecycle_script_state_v1, size) == 0u);
static_assert(offsetof(vise_timecycle_script_state_v1, script_modifier_index) == 4u);
static_assert(offsetof(vise_timecycle_script_state_v1, script_modifier_hash) == 8u);
static_assert(offsetof(vise_timecycle_script_state_v1, script_modifier_strength) == 12u);
static_assert(offsetof(vise_timecycle_script_state_v1, transition_modifier_index) == 16u);
static_assert(offsetof(vise_timecycle_script_state_v1, transition_modifier_hash) == 20u);
static_assert(offsetof(vise_timecycle_script_state_v1, transition_strength) == 24u);
static_assert(offsetof(vise_timecycle_script_state_v1, transition_rate) == 28u);
static_assert(offsetof(vise_timecycle_script_state_v1, transitioning_out) == 32u);
static_assert(offsetof(vise_timecycle_script_state_v1, interior_blend) == 36u);
static_assert(offsetof(vise_timecycle_script_state_v1, global_modifier_scale) == 40u);
static_assert(sizeof(vise_timecycle_script_state_v1) == 48u);

static_assert(offsetof(vise_timecycle_var_info_v1, size) == 0u);
static_assert(offsetof(vise_timecycle_var_info_v1, name_hash) == 4u);
static_assert(offsetof(vise_timecycle_var_info_v1, index) == 8u);
static_assert(offsetof(vise_timecycle_var_info_v1, blend_type) == 12u);
static_assert(offsetof(vise_timecycle_var_info_v1, default_value) == 16u);
static_assert(offsetof(vise_timecycle_var_info_v1, game_value) == 20u);
static_assert(offsetof(vise_timecycle_var_info_v1, effective_value) == 24u);
static_assert(offsetof(vise_timecycle_var_info_v1, overridden) == 28u);
static_assert(sizeof(vise_timecycle_var_info_v1) == 32u);

static_assert(offsetof(vise_timecycle_modifier_push_v1, size) == 0u);
static_assert(offsetof(vise_timecycle_modifier_push_v1, modifier_hash) == 4u);
static_assert(offsetof(vise_timecycle_modifier_push_v1, strength) == 8u);
static_assert(offsetof(vise_timecycle_modifier_push_v1, fade_seconds) == 12u);
static_assert(offsetof(vise_timecycle_modifier_push_v1, priority) == 16u);
static_assert(offsetof(vise_timecycle_modifier_push_v1, layer_order) == 20u);
static_assert(offsetof(vise_timecycle_modifier_push_v1, id) == 24u);
static_assert(offsetof(vise_timecycle_modifier_push_v1, modifier_name) == 88u);
static_assert(sizeof(vise_timecycle_modifier_push_v1) == 96u);

static_assert(offsetof(vise_timecycle_var_override_v1, size) == 0u);
static_assert(offsetof(vise_timecycle_var_override_v1, var_hash) == 4u);
static_assert(offsetof(vise_timecycle_var_override_v1, value) == 8u);
static_assert(offsetof(vise_timecycle_var_override_v1, alpha) == 12u);
static_assert(offsetof(vise_timecycle_var_override_v1, fade_seconds) == 16u);
static_assert(offsetof(vise_timecycle_var_override_v1, blend_mode) == 20u);
static_assert(offsetof(vise_timecycle_var_override_v1, priority) == 24u);
static_assert(offsetof(vise_timecycle_var_override_v1, id) == 32u);
static_assert(offsetof(vise_timecycle_var_override_v1, var_name) == 96u);
static_assert(sizeof(vise_timecycle_var_override_v1) == 104u);

static_assert(offsetof(vise_timecycle_stats_v1, size) == 0u);
static_assert(offsetof(vise_timecycle_stats_v1, loaded_modifiers) == 4u);
static_assert(offsetof(vise_timecycle_stats_v1, loaded_vars) == 8u);
static_assert(offsetof(vise_timecycle_stats_v1, active_game_modifiers) == 12u);
static_assert(offsetof(vise_timecycle_stats_v1, active_vise_modifiers) == 16u);
static_assert(offsetof(vise_timecycle_stats_v1, active_var_overrides) == 20u);
static_assert(offsetof(vise_timecycle_stats_v1, declarative_presets) == 24u);
static_assert(offsetof(vise_timecycle_stats_v1, hook_installed) == 28u);
static_assert(offsetof(vise_timecycle_stats_v1, frames_processed) == 32u);
static_assert(offsetof(vise_timecycle_stats_v1, modifiers_pushed) == 40u);
static_assert(offsetof(vise_timecycle_stats_v1, var_writes) == 48u);
static_assert(offsetof(vise_timecycle_stats_v1, faults) == 56u);
static_assert(sizeof(vise_timecycle_stats_v1) == 64u);

static_assert(offsetof(vise_timecycle_api_v1, size) == 0u);
static_assert(offsetof(vise_timecycle_api_v1, version) == 4u);
static_assert(offsetof(vise_timecycle_api_v1, ctx) == 8u);
static_assert(offsetof(vise_timecycle_api_v1, is_available) == 16u);
static_assert(offsetof(vise_timecycle_api_v1, status) == 24u);
static_assert(offsetof(vise_timecycle_api_v1, get_script_state) == 32u);
static_assert(offsetof(vise_timecycle_api_v1, find_modifier) == 40u);
static_assert(offsetof(vise_timecycle_api_v1, list_modifiers) == 48u);
static_assert(offsetof(vise_timecycle_api_v1, list_active_modifiers) == 56u);
static_assert(offsetof(vise_timecycle_api_v1, get_var) == 64u);
static_assert(offsetof(vise_timecycle_api_v1, push_modifier) == 72u);
static_assert(offsetof(vise_timecycle_api_v1, remove_modifier) == 80u);
static_assert(offsetof(vise_timecycle_api_v1, set_var_override) == 88u);
static_assert(offsetof(vise_timecycle_api_v1, remove_var_override) == 96u);
static_assert(offsetof(vise_timecycle_api_v1, apply_preset_json) == 104u);
static_assert(offsetof(vise_timecycle_api_v1, clear_owner) == 112u);
static_assert(offsetof(vise_timecycle_api_v1, stats) == 120u);
static_assert(sizeof(vise_timecycle_api_v1) == 128u);

namespace vise::core {

// ---------------------------------------------------------------------------
// Verified VI 1.0.2.1 PE gate, RVAs, prologues, and binary struct offsets
// ---------------------------------------------------------------------------

inline constexpr uint32_t kTimeCycleImageSize     = 0x0B06D000u;
inline constexpr uint32_t kTimeCycleCoffTimestamp = 0x6AF783D4u;

// Verified code RVAs.
inline constexpr uintptr_t kTimeCycleApplyQueuedRva      = 0x00494CA0u;
inline constexpr uintptr_t kTimeCyclePushActiveModRva    = 0x052A9890u;
inline constexpr uintptr_t kTimeCycleFindModifierRva     = 0x00494D20u;
inline constexpr uintptr_t kTimeCycleFindModifierIdxRva  = 0x00682040u;
inline constexpr uintptr_t kTimeCycleUpdateRva           = 0x052A9590u;
inline constexpr uintptr_t kTimeCycleApplyVarModsRva     = 0x052A9C70u;

// NearHook move length on 0x00494CA0:
//   56             push rsi
//   48 83 EC 20    sub  rsp, 0x20
//   31 C9          xor  ecx, ecx
//   31 F6          xor  esi, esi
// Exact 9-byte instruction boundary, zero RIP-relative operands, 16-byte aligned.
inline constexpr std::size_t kTimeCycleApplyQueuedMoveLen = 9u;
inline constexpr std::size_t kTimeCyclePrologueBytes      = 64u;

inline constexpr std::array<uint8_t, kTimeCyclePrologueBytes> kTimeCycleApplyQueuedPrologue = {
    0x56u, 0x48u, 0x83u, 0xECu, 0x20u, 0x31u, 0xC9u, 0x31u,
    0xF6u, 0xE8u, 0x12u, 0x4Du, 0xE1u, 0x04u, 0xB9u, 0x01u,
    0x00u, 0x00u, 0x00u, 0xE8u, 0x08u, 0x4Du, 0xE1u, 0x04u,
    0x66u, 0x89u, 0x35u, 0xA9u, 0x32u, 0x6Bu, 0x0Au, 0x66u,
    0x89u, 0x35u, 0xB2u, 0x32u, 0x6Bu, 0x0Au, 0x48u, 0x83u,
    0xC4u, 0x20u, 0x5Eu, 0xC3u, 0xCCu, 0xCCu, 0xCCu, 0xCCu,
    0x48u, 0x83u, 0xECu, 0x28u, 0x48u, 0x8Du, 0x0Du, 0xE5u,
    0x1Bu, 0x6Bu, 0x0Au, 0xBAu, 0xC7u, 0xA4u, 0x8Au, 0x80u,
};

inline constexpr std::array<uint8_t, kTimeCyclePrologueBytes> kTimeCyclePushActiveModPrologue = {
    0x56u, 0x57u, 0x48u, 0x83u, 0xECu, 0x38u, 0xC5u, 0xF8u,
    0x29u, 0x74u, 0x24u, 0x20u, 0xC5u, 0xF8u, 0x57u, 0xC0u,
    0xC5u, 0xF8u, 0x2Eu, 0xC1u, 0x77u, 0x61u, 0x8Bu, 0x41u,
    0x48u, 0xA8u, 0x40u, 0x75u, 0x5Au, 0x41u, 0x83u, 0xF8u,
    0xFFu, 0x75u, 0x04u, 0x44u, 0x8Bu, 0x41u, 0x50u, 0x84u,
    0xC0u, 0x0Fu, 0x88u, 0x8Au, 0x00u, 0x00u, 0x00u, 0x0Fu,
    0xB7u, 0x05u, 0xA2u, 0xE6u, 0x89u, 0x05u, 0x66u, 0x3Bu,
    0x05u, 0x9Du, 0xE6u, 0x89u, 0x05u, 0x74u, 0x45u, 0x48u,
};

inline constexpr std::array<uint8_t, kTimeCyclePrologueBytes> kTimeCycleFindModifierPrologue = {
    0x56u, 0x85u, 0xD2u, 0x0Fu, 0x84u, 0x81u, 0x00u, 0x00u,
    0x00u, 0x48u, 0x63u, 0x41u, 0x68u, 0x48u, 0x85u, 0xC0u,
    0x7Eu, 0x19u, 0x45u, 0x31u, 0xC0u, 0x42u, 0x39u, 0x54u,
    0xC1u, 0x48u, 0x74u, 0x0Au, 0x49u, 0xFFu, 0xC0u, 0x4Cu,
    0x39u, 0xC0u, 0x75u, 0xF1u, 0xEBu, 0x05u, 0x42u, 0x8Bu,
    0x54u, 0xC1u, 0x4Cu, 0x44u, 0x0Fu, 0xB7u, 0x81u, 0x90u,
    0x00u, 0x00u, 0x00u, 0x4Du, 0x85u, 0xC0u, 0x74u, 0x52u,
    0x48u, 0x8Bu, 0x89u, 0x88u, 0x00u, 0x00u, 0x00u, 0x4Du,
};

inline constexpr std::array<uint8_t, kTimeCyclePrologueBytes> kTimeCycleFindModifierIdxPrologue = {
    0x56u, 0x48u, 0x83u, 0xECu, 0x20u, 0x48u, 0x89u, 0xCEu,
    0xE8u, 0xD3u, 0x2Cu, 0xE1u, 0xFFu, 0x0Fu, 0xB7u, 0x56u,
    0x78u, 0x48u, 0x89u, 0xC1u, 0xB8u, 0xFFu, 0xFFu, 0xFFu,
    0xFFu, 0x48u, 0x85u, 0xD2u, 0x74u, 0x25u, 0x4Cu, 0x8Bu,
    0x46u, 0x70u, 0xC1u, 0xE2u, 0x03u, 0x4Du, 0x89u, 0xC1u,
    0x49u, 0x39u, 0x09u, 0x74u, 0x0Cu, 0x49u, 0x83u, 0xC1u,
    0x08u, 0x48u, 0x83u, 0xC2u, 0xF8u, 0x75u, 0xF1u, 0xEBu,
    0x0Au, 0x4Du, 0x29u, 0xC1u, 0x49u, 0xC1u, 0xE9u, 0x03u,
};

// Verified global data RVAs.
inline constexpr uintptr_t kTimeCycleSingletonRva         = 0x0AB468C0u; // g_timeCycle
inline constexpr uintptr_t kTimeCycleFrameVarsRva         = 0x0AB48D40u; // g_timeCycle + 0x2480
inline constexpr uintptr_t kTimeCycleVarInfoStaticRva     = 0x065D9A20u; // .rdata TcVarInfo[1407]
inline constexpr uintptr_t kTimeCycleVarInfoPtrRva        = 0x0AB7ED20u; // runtime const TcVarInfo*
inline constexpr uintptr_t kTimeCycleVarNameMapSortedRva  = 0x0764B2C0u; // u8
inline constexpr uintptr_t kTimeCycleVarNameMapPtrRva     = 0x0764B2C8u; // TcVarNameEntry*
inline constexpr uintptr_t kTimeCycleVarNameMapCountRva   = 0x0764B2D0u; // u16
inline constexpr uintptr_t kTimeCycleFrameTimeRva         = 0x0ABBEF4Cu; // f32 g_frameTime

// Verified offsets within g_timeCycle (base RVA 0x0AB468C0).
inline constexpr std::size_t kTcOffAliasEntries           = 0x0048u; // 4 x {u32 from, u32 to}
inline constexpr std::size_t kTcOffAliasCount             = 0x0068u; // i32 (0..4)
inline constexpr std::size_t kTcOffModifiersPtr           = 0x0070u; // tcModifier**
inline constexpr std::size_t kTcOffModifiersCount         = 0x0078u; // u16
inline constexpr std::size_t kTcOffModifiersCap           = 0x007Au; // u16
inline constexpr std::size_t kTcOffModifierMapSorted      = 0x0080u; // u8
inline constexpr std::size_t kTcOffModifierMapPtr         = 0x0088u; // TcModifierMapEntry*
inline constexpr std::size_t kTcOffModifierMapCount       = 0x0090u; // u16
inline constexpr std::size_t kTcOffModifierMapCap         = 0x0092u; // u16
inline constexpr std::size_t kTcOffRegionHashesPtr        = 0x15F8u; // u32*
inline constexpr std::size_t kTcOffRegionHashesCount      = 0x1600u; // u16
inline constexpr std::size_t kTcOffActiveMainPtr          = 0x16A0u; // TcActiveModifierRaw*
inline constexpr std::size_t kTcOffActiveMainCount        = 0x16A8u; // u16
inline constexpr std::size_t kTcOffActiveMainCap          = 0x16AAu; // u16
inline constexpr std::size_t kTcOffActiveExtraPtr         = 0x16B0u; // TcActiveModifierRaw*
inline constexpr std::size_t kTcOffActiveExtraCount       = 0x16B8u; // u16
inline constexpr std::size_t kTcOffActiveExtraCap         = 0x16BAu; // u16
inline constexpr std::size_t kTcOffFrameVars              = 0x2480u; // float[1407]
inline constexpr std::size_t kTcOffScriptModIndex         = 0x5244u; // i32
inline constexpr std::size_t kTcOffScriptModStrength      = 0x5248u; // f32
inline constexpr std::size_t kTcOffTransitionModIndex     = 0x524Cu; // i32
inline constexpr std::size_t kTcOffTransitionStrength     = 0x5250u; // f32
inline constexpr std::size_t kTcOffTransitionRate         = 0x5254u; // f32
inline constexpr std::size_t kTcOffTransitioningOut       = 0x5258u; // u8
inline constexpr std::size_t kTcOffInteriorBlend          = 0x554Cu; // f32
inline constexpr std::size_t kTcOffGlobalModifierScale    = 0x5560u; // f32
inline constexpr std::size_t kTcSingletonMinSize          = 0x5564u;

// Verified tcModifier binary layout (sizeof == 0x60).
inline constexpr std::size_t kTcModSize                   = 0x60u;
inline constexpr std::size_t kTcModOffVarModCap           = 0x00u; // u32
inline constexpr std::size_t kTcModOffVarModCount         = 0x04u; // u32
inline constexpr std::size_t kTcModOffVarModsPtr          = 0x08u; // TcVarModRaw*
inline constexpr std::size_t kTcModOffExtraPassMarker     = 0x20u; // u32
inline constexpr std::size_t kTcModOffChildrenPtr         = 0x28u; // TcChildModRaw*
inline constexpr std::size_t kTcModOffChildCount          = 0x30u; // u16
inline constexpr std::size_t kTcModOffChildCap            = 0x32u; // u16
inline constexpr std::size_t kTcModOffNameHash            = 0x38u; // u32 JOAAT32
inline constexpr std::size_t kTcModOffFlags               = 0x48u; // u32
inline constexpr std::size_t kTcModOffPriority            = 0x50u; // i32
inline constexpr std::size_t kTcModOffCurveIndex          = 0x54u; // i32
inline constexpr std::size_t kTcModOffStrengthScale       = 0x58u; // f32

inline constexpr uint32_t kTcModFlagInteriorScaled        = 0x00000004u;
inline constexpr uint32_t kTcModFlagDisabled              = 0x00000040u;
inline constexpr uint32_t kTcModFlagExtraPass             = 0x00000080u;
inline constexpr uint32_t kTcModFlagGlobalScaled          = 0x00000200u;

// Verified binary table strides & limits.
inline constexpr uint32_t    kTimeCycleVarCount           = 1407u; // 0x57F
inline constexpr uint32_t    kTimeCycleMaxVarsBound       = 8192u;
inline constexpr uint32_t    kTimeCycleMaxModifiersBound  = 4096u;
inline constexpr uint32_t    kTimeCycleMaxAliases         = 4u;
inline constexpr std::size_t kTimeCycleMaxActiveSnapshot  = 128u;
inline constexpr std::size_t kTimeCycleMaxViseModifiers   = 64u;
inline constexpr std::size_t kTimeCycleMaxViseVarOverrides = 512u;
inline constexpr std::size_t kTimeCycleMaxJsonBytes       = 64u * 1024u;
inline constexpr std::size_t kTimeCycleMaxJsonDepth       = 8u;
inline constexpr std::size_t kTimeCycleMaxPresetModifiers = 32u;
inline constexpr std::size_t kTimeCycleMaxPresetVars      = 256u;
inline constexpr float       kTimeCycleMaxModifierStrength = 10.0f;
inline constexpr float       kTimeCycleMaxFadeSeconds     = 3600.0f;

// Verified binary raw table entry layouts.
struct TcAliasEntryRaw {
    uint32_t from_hash = 0u;
    uint32_t to_hash = 0u;
};
static_assert(sizeof(TcAliasEntryRaw) == 8u);

struct TcModifierMapEntryRaw {
    uint32_t hash = 0u;
    uint32_t pad0 = 0u;
    uintptr_t modifier_ptr = 0u;
};
static_assert(sizeof(TcModifierMapEntryRaw) == 16u);

struct TcActiveModifierRaw {
    uintptr_t modifier_ptr = 0u;
    float     strength = 0.0f;
    int32_t   priority = 0;
    int32_t   aux0 = -1;
    int32_t   aux1 = -1;
};
static_assert(sizeof(TcActiveModifierRaw) == 0x18u);

struct TcVarInfoRaw {
    uint32_t id = 0u;
    uint32_t name_hash = 0u;
    float    default_value = 0.0f;
    float    aux_value = 0.0f;
    uint32_t flags = 0u;
    uint32_t blend_type = 0u;
};
static_assert(sizeof(TcVarInfoRaw) == 0x18u);

struct TcVarNameEntryRaw {
    uint32_t hash = 0u;
    uint32_t index = 0u;
};
static_assert(sizeof(TcVarNameEntryRaw) == 8u);

// ASCII case-folded JOAAT32 matching VI atStringHash (0x144FC2180).
[[nodiscard]] constexpr uint32_t timecycle_joaat(std::string_view text) noexcept
{
    uint32_t h = 0u;
    for (const char ch : text) {
        auto c = static_cast<unsigned char>(ch);
        if (c >= 'A' && c <= 'Z')
            c = static_cast<unsigned char>(c + 32u);
        h += c;
        h += (h << 10u);
        h ^= (h >> 6u);
    }
    h += (h << 3u);
    h ^= (h >> 11u);
    h += (h << 15u);
    return h;
}

// Binary-verified VI 1.0.2.1 atmosphere / visual timecycle variable channel
// descriptor (indices and JOAAT32 hashes proved from tcVarInfo[1407] @ 0x065D9A20).
struct TimeCycleKnownVar {
    std::string_view alias;      // friendly short alias (e.g. "fog_density")
    std::string_view rage_name;  // exact 1.0.2.1 XML / tcVarInfo variable name
    uint32_t         hash;       // verified JOAAT32 hash
    uint32_t         index;      // verified 1.0.2.1 frame array slot [0..1406]
    float            default_value;
    uint32_t         blend_type;
};

// Returns the table of binary-verified well-known atmosphere / visual channels.
[[nodiscard]] std::span<const TimeCycleKnownVar> known_timecycle_vars() noexcept;

// Resolves a friendly alias (e.g. "fog_density", "exposure", "bloom",
// "vignette", "sky_intensity", "sun_intensity", "wind_speed_mult",
// "wetness_max"), exact RAGE variable name, or "0x..." hex literal to a
// JOAAT32 hash. Returns 0 on empty/invalid input.
[[nodiscard]] uint32_t resolve_timecycle_var_hash(std::string_view name_or_alias) noexcept;

// Looks up a verified known channel by JOAAT32 hash (nullptr if not in the curated list).
[[nodiscard]] const TimeCycleKnownVar* find_known_timecycle_var(uint32_t hash) noexcept;

// ---------------------------------------------------------------------------
// Declarative *.timecycle.json preset data model & strict parser
// ---------------------------------------------------------------------------

struct TimeCyclePresetModifier {
    std::string name;
    uint32_t    hash = 0u;
    float       strength = 1.0f;
    int32_t     priority = -1; // -1 = use modifier's native priority
    int32_t     layer_order = 0;
};

struct TimeCyclePresetVar {
    std::string name;
    uint32_t    hash = 0u;
    float       value = 0.0f;
    float       alpha = 1.0f;
    uint32_t    blend_mode = VISE_TC_BLEND_REPLACE;
    int32_t     priority = 0;
    bool        has_priority = false;
};

struct TimeCyclePreset {
    std::string id;
    std::string name;
    std::string source_path;
    int32_t     priority = 0;
    float       fade_in = 0.0f;
    float       fade_out = 0.0f;
    bool        enabled = true;
    std::vector<TimeCyclePresetModifier> modifiers;
    std::vector<TimeCyclePresetVar>      vars;
};

struct TimeCycleScanIssue {
    std::string source;
    std::string reason;
};

struct TimeCycleScanReport {
    std::size_t loaded_presets = 0u;
    std::size_t skipped_disabled = 0u;
    std::size_t skipped_duplicates = 0u;
    std::vector<TimeCycleScanIssue> issues;
};

// Strict declarative *.timecycle.json parser (64 KiB cap, max depth 8, rejects
// BOM, invalid UTF-8, NUL bytes, duplicate keys, __proto__, non-finite floats,
// out-of-range strengths/alphas/fades). Requires `schema: "vise.timecycle.v1"`.
[[nodiscard]] bool parse_timecycle_preset_json(std::string_view json,
                                               TimeCyclePreset& out,
                                               std::string& error,
                                               std::string_view fallback_id = {});

// Validates a package-relative *.timecycle.json path (no '..', no absolute
// path, no drive letter, '/' separators, ends with '.timecycle.json').
[[nodiscard]] bool validate_timecycle_relative_path(std::string_view rel_path,
                                                    std::string* error = nullptr);

// ---------------------------------------------------------------------------
// Portable memory abstraction & TimeCycleManager
// ---------------------------------------------------------------------------

using TimeCycleReadBytesFn = bool (*)(uintptr_t addr, void* dst, std::size_t size,
                                      void* user) noexcept;
using TimeCycleWriteBytesFn = bool (*)(uintptr_t addr, const void* src, std::size_t size,
                                       void* user) noexcept;
using TimeCyclePushModFn = void (*)(uintptr_t modifier_ptr, float strength, int32_t priority,
                                    void* user);
using TimeCycleFaultCallback = void (*)(const char* stage, const void* target,
                                        const FaultReport& report) noexcept;

struct TimeCycleMemoryBinding {
    uintptr_t singleton_addr = 0u;        // g_timeCycle (0x0AB468C0)
    uintptr_t frame_vars_addr = 0u;       // g_timeCycle + 0x2480 (0x0AB48D40)
    uint32_t  frame_var_capacity = 0u;    // >= 1407 on stock 1.0.2.1
    uintptr_t var_name_map_ptr_addr = 0u; // 0x0764B2C8
    uintptr_t var_name_map_cnt_addr = 0u; // 0x0764B2D0
    uintptr_t var_info_ptr_addr = 0u;     // 0x0AB7ED20 (optional runtime ptr)
    uintptr_t var_info_static_addr = 0u;  // 0x065D9A20 (optional static table)
    uintptr_t frame_time_addr = 0u;       // 0x0ABBEF4C (optional f32 dt)
    uint32_t  var_info_count = 0u;        // 1407 on stock 1.0.2.1

    TimeCycleReadBytesFn  read_bytes = nullptr;
    TimeCycleWriteBytesFn write_bytes = nullptr;
    TimeCyclePushModFn    push_active_modifier = nullptr;
    void*                 callback_user = nullptr;
};

// Pure-logic blend evaluator matching VISE_TC_BLEND_* semantics.
// Returns `current` unchanged if target or result is non-finite.
[[nodiscard]] float apply_timecycle_var_blend(float current,
                                              float target,
                                              float alpha,
                                              uint32_t blend_mode) noexcept;

class TimeCycleManager {
public:
    TimeCycleManager();
    ~TimeCycleManager();

    TimeCycleManager(const TimeCycleManager&) = delete;
    TimeCycleManager& operator=(const TimeCycleManager&) = delete;

    // Binds to a live VI 1.0.2.1 PE image. Verifies image size, optional
    // COFF timestamp (0 skips timestamp check), and 64-byte prologues of
    // 0x00494CA0 / 0x052A9890 / 0x00494D20 / 0x00682040 without patching yet.
    // Hook arms lazily on first active override/push or explicit install_hook().
    bool attach_game_image(uintptr_t image_base,
                           std::size_t image_size,
                           uint32_t coff_timestamp = 0u,
                           TimeCycleFaultCallback on_fault = nullptr,
                           std::string* out_error = nullptr);

    // Binds to synthetic/offline test memory (portable across Windows & Linux).
    bool attach_synthetic(const TimeCycleMemoryBinding& binding,
                          TimeCycleFaultCallback on_fault = nullptr,
                          std::string* out_error = nullptr);

    // Installs the 9-byte NearHook on 0x00494CA0 on a live attached game image.
    // Idempotent when already installed; returns true immediately on synthetic.
    bool install_hook(std::string* out_error = nullptr);

    // Uninstalls hook (keeping stub/trampoline mapped safely) and clears live binding.
    void shutdown() noexcept;

    [[nodiscard]] bool is_available() const noexcept;
    [[nodiscard]] bool hook_installed() const noexcept;
    [[nodiscard]] const char* status_string() const noexcept;

    // Scans `<runner_root>/mods/timecycle/*.timecycle.json` and one-folder
    // packages in `<packages_root>` declaring `"timecycle": [...]` inside
    // `vise.mod.json`. Active presets register under owner_tag = 0.
    TimeCycleScanReport scan_and_load(const std::filesystem::path& runner_root,
                                      const std::filesystem::path& packages_root);

    // Introspection.
    [[nodiscard]] vise_status_t get_script_state(
        vise_timecycle_script_state_v1& out) noexcept;
    [[nodiscard]] vise_status_t find_modifier(
        uint32_t name_hash,
        const char* name_or_null,
        vise_timecycle_modifier_info_v1& out) noexcept;
    [[nodiscard]] vise_status_t list_modifiers(
        vise_timecycle_modifier_info_v1* out,
        uint32_t cap,
        uint32_t& out_count) noexcept;
    [[nodiscard]] vise_status_t list_active_modifiers(
        vise_timecycle_active_entry_v1* out,
        uint32_t cap,
        uint32_t& out_count) noexcept;
    [[nodiscard]] vise_status_t get_var(
        uint32_t var_hash,
        const char* name_or_null,
        vise_timecycle_var_info_v1& out) noexcept;

    // Layered per-owner modifier stack & variable override control.
    [[nodiscard]] vise_status_t push_modifier(
        uint64_t owner_tag,
        const vise_timecycle_modifier_push_v1& req,
        std::string* out_error = nullptr);
    [[nodiscard]] vise_status_t remove_modifier(
        uint64_t owner_tag,
        const char* id,
        float fade_out_seconds = 0.0f) noexcept;

    [[nodiscard]] vise_status_t set_var_override(
        uint64_t owner_tag,
        const vise_timecycle_var_override_v1& req,
        std::string* out_error = nullptr);
    [[nodiscard]] vise_status_t remove_var_override(
        uint64_t owner_tag,
        const char* id,
        uint32_t var_hash = 0u,
        const char* var_name_or_null = nullptr,
        float fade_out_seconds = 0.0f) noexcept;

    [[nodiscard]] vise_status_t apply_preset(
        uint64_t owner_tag,
        const TimeCyclePreset& preset,
        float fade_seconds_override = -1.0f,
        std::string* out_error = nullptr);
    [[nodiscard]] vise_status_t apply_preset_json(
        uint64_t owner_tag,
        std::string_view json,
        float fade_seconds_override = -1.0f,
        std::string* out_error = nullptr);

    // Removes all modifier layers and variable overrides owned by owner_tag.
    // Returns total removed entries.
    [[nodiscard]] uint32_t clear_owner(uint64_t owner_tag) noexcept;

    [[nodiscard]] vise_status_t get_stats(vise_timecycle_stats_v1& out) noexcept;

    // Portable frame execution driver (invoked by live NearHook detour on
    // 0x00494CA0 and directly by offline unit tests).
    // `original_apply` runs between pre-apply (active stack capture + VISE
    // PushActiveModifier) and post-apply (game var capture + VISE var blend).
    // When `dt_override < 0.0f`, reads g_frameTime from the bound memory.
    void run_frame_cycle(void (*original_apply)(void* user),
                         void* original_user,
                         float dt_override = -1.0f) noexcept;

    // Live NearHook entry point.
    void on_live_apply_queued() noexcept;

    // Builds the internal C-ABI v1 table pointing at this manager.
    [[nodiscard]] vise_timecycle_api_v1 api() noexcept;

    // Size-safe copy matching vise_core_get_modshop_api_v1 / durability semantics.
    [[nodiscard]] int copy_api(void* out_api, uint32_t api_size) noexcept;

private:
    struct ModifierLayer {
        uint64_t    owner_tag = 0u;
        uint64_t    seq = 0u;
        std::string id;
        uint32_t    modifier_hash = 0u;
        int32_t     priority = -1;
        int32_t     layer_order = 0;
        float       current_strength = 0.0f;
        float       target_strength = 0.0f;
        float       fade_rate = 0.0f; // strength units per second (0 = instant)
        bool        removing = false;
    };

    struct VarOverrideLayer {
        uint64_t    owner_tag = 0u;
        uint64_t    seq = 0u;
        std::string id;
        uint32_t    var_hash = 0u;
        float       value = 0.0f;
        float       current_alpha = 0.0f;
        float       target_alpha = 0.0f;
        float       fade_rate = 0.0f; // alpha units per second (0 = instant)
        uint32_t    blend_mode = VISE_TC_BLEND_REPLACE;
        int32_t     priority = 0;
        bool        removing = false;
    };

    struct CapturedVarSample {
        uint32_t index = 0u;
        float    game_value = 0.0f;
        float    effective_value = 0.0f;
        bool     overridden = false;
    };

    bool read_mem(const char* stage, uintptr_t addr, void* dst, std::size_t size) noexcept;
    bool write_mem(const char* stage, uintptr_t addr, const void* src, std::size_t size) noexcept;
    void record_fault(const char* stage, uintptr_t addr, const FaultReport& report) noexcept;

    bool ensure_hook_installed_locked(std::string* out_error);
    bool resolve_modifier_ptr_unlocked(uint32_t hash,
                                       uintptr_t& out_mod_ptr,
                                       int32_t& out_index) noexcept;
    bool read_modifier_info_unlocked(uintptr_t mod_ptr,
                                     int32_t index,
                                     vise_timecycle_modifier_info_v1& out) noexcept;
    bool resolve_var_index_unlocked(uint32_t hash,
                                    uint32_t& out_index,
                                    uint32_t& out_blend_type,
                                    float& out_default_value) noexcept;
    void capture_active_queue_unlocked(uintptr_t queue_ptr_addr,
                                       uintptr_t queue_cnt_addr,
                                       uint8_t pass,
                                       std::vector<vise_timecycle_active_entry_v1>& dst) noexcept;
    float read_frame_dt_unlocked(float dt_override) noexcept;

    mutable std::mutex mutex_;

    TimeCycleMemoryBinding binding_{};
    TimeCycleFaultCallback on_fault_ = nullptr;
#if VISE_NEAR_HOOK_WIN64 || defined(PENGVIN_NATIVE)
    uintptr_t              image_base_ = 0u;
    std::size_t            image_size_ = 0u;
    uintptr_t              apply_queued_addr_ = 0u;
    uintptr_t              push_active_mod_addr_ = 0u;
    std::atomic<void*>     apply_original_{nullptr};
#endif

    bool attached_ = false;
    bool synthetic_ = false;
    bool prologue_mismatch_ = false;

    NearHook              apply_hook_{};
    std::atomic<bool>     hook_installed_{false};
    std::atomic<bool>     faulted_{false};
    std::atomic<bool>     shutting_down_{false};
    std::atomic<uint32_t> in_flight_{0u};

    uint64_t next_seq_ = 1u;
    std::vector<ModifierLayer>    modifier_layers_;
    std::vector<VarOverrideLayer> var_overrides_;
    std::vector<std::string>      declarative_preset_ids_;

    // Latest frame snapshots published by run_frame_cycle.
    std::vector<vise_timecycle_active_entry_v1> last_active_snapshot_;
    uint32_t                                    last_active_game_count_ = 0u;
    std::vector<CapturedVarSample>              last_var_samples_;

    // Telemetry counters.
    std::atomic<uint64_t> frames_processed_{0u};
    std::atomic<uint64_t> modifiers_pushed_{0u};
    std::atomic<uint64_t> var_writes_{0u};
    std::atomic<uint64_t> faults_{0u};
};

// Process-wide TimeCycleManager singleton for vise_core wiring.
[[nodiscard]] TimeCycleManager& timecycle_manager() noexcept;

} // namespace vise::core

#endif // __cplusplus
