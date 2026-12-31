#pragma once

// Binary-verified VI 1.0.2.1 scripted-animation layout and vise.anim helpers.
// Dict and clip arguments are lowercased JOAAT32 hashes.

#include <vise.hpp>

#include <algorithm>
#include <cmath>
#include <cstddef>
#include <cstdint>
#include <limits>
#include <string>
#include <string_view>
#include <vector>

namespace vise::luau::anim {

inline constexpr uint64_t kRequestAnimDict = 0xCDE06B4B579D5D52ULL;
inline constexpr uint64_t kHasAnimDictLoaded = 0xFF64BF35D8009017ULL;
inline constexpr uint64_t kRemoveAnimDict = 0xAC5CC2B9B89CEBAFULL;
inline constexpr uint64_t kDoesAnimDictExist = 0xF280EAF2AC80BB34ULL;
inline constexpr uint64_t kPlayEntityScriptedAnim = 0xB818030E885E113AULL;
inline constexpr uint64_t kStopAnimTask = 0x2BF15FF56800C95EULL;
inline constexpr uint64_t kStopAnimPlayback = 0x2DC73A2E11F7366DULL;
inline constexpr uint64_t kIsEntityPlayingAnim = 0x593B6EB7211B62A3ULL;
inline constexpr uint64_t kStopEntityAnim = 0x79216EA6879A6E26ULL;

// VI 1.0.2.1 MoVE signal, ped blackboard, and task-transition natives.
// Cell counts are the binary ABI: a ped handle is two cells.
inline constexpr uint64_t kSendSignalToPed = 0x78C7A7C05A6882F3ULL;                 // h,u32->
inline constexpr uint64_t kPedBlackboardTriggerEvent = 0xAEAA97FF9C8439D2ULL;      // h,u32->
inline constexpr uint64_t kSetPedBlackboardBool = 0xE734F08A346BFE06ULL;           // h,u32,b,i32->
inline constexpr uint64_t kSetPedBlackboardFloat = 0xB0141D42BC83F724ULL;          // h,u32,f32,i32->
inline constexpr uint64_t kSetPedBlackboardInt = 0xB3C09450A0ACFEF3ULL;            // h,u32,i32,i32->
inline constexpr uint64_t kSetPedBlackboardHash = 0x30E9A1F2589D3629ULL;           // h,u32,u32,i32->
inline constexpr uint64_t kGetPedBlackboardBool = 0x67D296BAB670D188ULL;           // h,u32->b
inline constexpr uint64_t kGetPedBlackboardFloat = 0xEE704BA1A91A72B2ULL;          // h,u32->f32
inline constexpr uint64_t kGetPedBlackboardInt = 0xEA39920003C072AFULL;            // h,u32->i32
inline constexpr uint64_t kGetPedBlackboardHash = 0x4406F5C340A186E4ULL;           // h,u32->u32
inline constexpr uint64_t kRequestTaskInteractionStateTransition = 0x12066AC5987D965FULL; // h,u32,b->b

inline constexpr std::string_view kNetworkDefKind = "network_def";

inline constexpr uint64_t kFlagLoop = 1ULL << 0u;
inline constexpr uint64_t kFlagHoldLastFrame = 1ULL << 1u;
inline constexpr uint64_t kFlagUpperBody = 1ULL << 4u;
inline constexpr uint64_t kFlagSecondary = 1ULL << 5u;
inline constexpr uint64_t kFlagAdditive = 1ULL << 17u;
inline constexpr uint64_t kFlagUpperBodyOnly = 1ULL << 21u;
inline constexpr uint64_t kFlagBlockIk = 1ULL << 26u;

inline constexpr uint64_t kIkDisableLeg = 1ULL << 0u;
inline constexpr uint64_t kIkDisableArm = 1ULL << 1u;
inline constexpr uint64_t kIkDisableHead = 1ULL << 2u;
inline constexpr uint64_t kIkDisableTorso = 1ULL << 3u;
inline constexpr uint64_t kIkDisableAll = 0xFULL;

inline constexpr std::size_t kMaxPendingPlaysPerScript = 64u;
inline constexpr double kDefaultPlayTimeoutSec = 5.0;

// Size-tagged optional export from vise-vfs.asi: vise_vfs_get_anim_catalog_v1.
struct VfsAnimCatalogV1 {
    uint32_t size = 0;
    uint16_t abi_major = 0;
    uint16_t abi_minor = 0;
    uint64_t (VISE_CALL* generation)() = nullptr;
    std::size_t (VISE_CALL* copy_snapshot_json)(char* dst, std::size_t cap) = nullptr;
};

inline constexpr float kDefaultBlendDurationSec = 0.25f;
inline constexpr float kMaxLegacyBlendRate = 32.0f;

struct alignas(16) ScriptedAnimParams {
    uint64_t header = 0u;              // +0x00: reserved 8-byte header (unread)
    uint32_t anim_dict_hash = 0u;      // +0x08: JOAAT32 anim dict hash ([r14+0x70])
    uint32_t anim_clip_hash = 0u;      // +0x0C: JOAAT32 anim clip hash ([r14+0x74])
    float start_phase = 0.0f;          // +0x10: initial phase [0..1] ([r14+0x78], SetPhase)
    float playback_rate = 1.0f;        // +0x14: speed multiplier ([r14+0x7C], SetRate)
    float weight = 1.0f;               // +0x18: blend weight [0..1] ([r14+0x94])
    uint32_t filter_hash = 0u;         // +0x1C: JOAAT32 bone/frame filter hash ([r14+0xC0], SetFilter)
    float blend_in_duration = 0.25f;   // +0x20: blend-in duration in seconds ([task+0xA94]/[r14+0xDC])
    float blend_out_duration = 0.25f;  // +0x24: blend-out duration in seconds ([task+0xA98]/[r14+0xFC])
    int32_t duration_ms = -1;          // +0x28: duration in ms (-1 = full/loop, [r14+0x1A0])
    uint8_t pad_2c[0x0C]{};            // +0x2C..+0x37: sync/time flags ([r14+0x1C4]) & extra flags ([task+0x518])
    uint64_t anim_flags = 0u;          // +0x38: eAnimFlags 64-bit bitfield ([task+0x500])
    uint64_t secondary_flags = 0u;     // +0x40: secondary anim flags ([task+0x510])
    uint64_t ik_control_flags = 0u;    // +0x48: eIkControlFlags 64-bit bitfield ([task+0x508])
    float blend_in_override = -1.0f;   // +0x50: [task+0xAA0]; <0 lets State 0 (0x0111638E) use +0x20
    uint32_t pad_54 = 0u;              // +0x54: [task+0xAF8]
    float initial_pos[3]{};            // +0x58: optional world position
    uint32_t pad_64 = 0u;              // +0x64
    float initial_rot[3]{};            // +0x68: optional world rotation (degrees)
    uint32_t pad_74 = 0u;              // +0x74
    uint32_t facial_clip_hash = 0u;    // +0x78: optional facial clip hash ([r14+0x19C])
    uint32_t pad_7c[3]{};              // +0x7C..+0x87 (+0x7C -> [r14+0x188])
    uint8_t b_flag = 0u;               // +0x88: b_use_clip_set (0 = anim dict mode, 1 = clip set mode)
    uint8_t pad_89[7]{};               // +0x89..+0x8F
};

static_assert(sizeof(ScriptedAnimParams) == 0x90u, "ScriptedAnimParams must be 0x90 bytes");
static_assert(alignof(ScriptedAnimParams) == 16u);
static_assert(offsetof(ScriptedAnimParams, header) == 0x00u);
static_assert(offsetof(ScriptedAnimParams, anim_dict_hash) == 0x08u);
static_assert(offsetof(ScriptedAnimParams, anim_clip_hash) == 0x0Cu);
static_assert(offsetof(ScriptedAnimParams, start_phase) == 0x10u);
static_assert(offsetof(ScriptedAnimParams, playback_rate) == 0x14u);
static_assert(offsetof(ScriptedAnimParams, weight) == 0x18u);
static_assert(offsetof(ScriptedAnimParams, filter_hash) == 0x1Cu);
static_assert(offsetof(ScriptedAnimParams, blend_in_duration) == 0x20u);
static_assert(offsetof(ScriptedAnimParams, blend_out_duration) == 0x24u);
static_assert(offsetof(ScriptedAnimParams, duration_ms) == 0x28u);
static_assert(offsetof(ScriptedAnimParams, anim_flags) == 0x38u);
static_assert(offsetof(ScriptedAnimParams, secondary_flags) == 0x40u);
static_assert(offsetof(ScriptedAnimParams, ik_control_flags) == 0x48u);
static_assert(offsetof(ScriptedAnimParams, blend_in_override) == 0x50u);
static_assert(offsetof(ScriptedAnimParams, initial_pos) == 0x58u);
static_assert(offsetof(ScriptedAnimParams, initial_rot) == 0x68u);
static_assert(offsetof(ScriptedAnimParams, facial_clip_hash) == 0x78u);
static_assert(offsetof(ScriptedAnimParams, b_flag) == 0x88u);

struct AnimPlayOptions {
    float blend_in = 4.0f;
    float blend_out = 4.0f;
    float rate = 1.0f;
    int32_t duration_ms = -1;
    float start_phase = 0.0f;
    float weight = 1.0f;
    bool loop = false;
    bool hold_last_frame = false;
    bool upper_body = false;
    bool secondary = false;
    bool additive = false;
    bool block_ik = false;
    uint64_t extra_flags = 0u;
    uint64_t secondary_flags = 0u;
    uint64_t ik_flags = 0u;
    uint32_t filter_hash_lo = 0u;
    uint32_t filter_hash_hi = 0u;
    float pos[3]{};
    float rot[3]{};
};

#ifdef _MSC_VER
#pragma warning(push)
#pragma warning(disable : 4324)
#endif
struct PendingAnimPlay {
    ScriptedAnimParams params{};
    vise::NativeHandle entity{};
    uint32_t dict_hash = 0u;
    uint32_t clip_hash = 0u;
    double timeout_sec = kDefaultPlayTimeoutSec;
    double elapsed_sec = 0.0;
};
#ifdef _MSC_VER
#pragma warning(pop)
#endif

struct AnimScriptResources {
    std::vector<uint32_t> owned_dicts;
    std::vector<PendingAnimPlay> pending;
};

struct AnimClipInfo {
    std::string name;
    uint32_t hash32 = 0u;
    double duration = 0.0;
};

// One row of the MoVE definition table. `hash` is the JOAAT32 the catalog stores.
// `kind` is bool, float, int, hash, request, or type_<n>. `name` is set only when
// the payload carried one; a mounted .mrf does not.
struct AnimGraphSignal {
    uint32_t hash = 0u;
    bool has_hash = false;
    std::string kind;
    bool has_kind = false;
    std::string name;
};

struct CustomAnimAsset {
    std::string kind;
    std::string name;
    std::string path;
    uint32_t hash32 = 0u;
    uint32_t str_index = 0u;
    bool addon = false;
    std::vector<AnimClipInfo> clips;
    bool has_name_hash = false;
    uint32_t name_hash = 0u;
    bool has_version = false;
    uint32_t version = 0u;
    bool has_state_count = false;
    uint32_t state_count = 0u;
    bool has_signal_count = false;
    uint32_t signal_count = 0u;
    bool has_signals = false;
    std::vector<AnimGraphSignal> signals;
};

enum class HashParseKind { ok, empty, invalid };

struct HashParse {
    HashParseKind kind = HashParseKind::invalid;
    uint32_t value = 0u;
};

[[nodiscard]] inline uint32_t joaat32_lower(std::string_view text) noexcept
{
    uint32_t hash = 0u;
    for (unsigned char byte : text) {
        if (byte >= 'A' && byte <= 'Z')
            byte = static_cast<unsigned char>(byte - 'A' + 'a');
        hash += static_cast<uint32_t>(byte);
        hash += (hash << 10u);
        hash ^= (hash >> 6u);
    }
    hash += (hash << 3u);
    hash ^= (hash >> 11u);
    hash += (hash << 15u);
    return hash;
}

[[nodiscard]] inline HashParse parse_anim_hash_text(std::string_view raw) noexcept
{
    std::size_t begin = 0u;
    std::size_t end = raw.size();
    while (begin < end && (raw[begin] == ' ' || raw[begin] == '\t'))
        ++begin;
    while (end > begin && (raw[end - 1u] == ' ' || raw[end - 1u] == '\t'))
        --end;
    if (begin >= end)
        return {HashParseKind::empty, 0u};
    const std::string_view text = raw.substr(begin, end - begin);
    if (text.size() >= 2u && text[0] == '0' && (text[1] == 'x' || text[1] == 'X')) {
        if (text.size() < 3u || text.size() > 10u)
            return {HashParseKind::invalid, 0u};
        uint32_t value = 0u;
        for (std::size_t i = 2u; i < text.size(); ++i) {
            const unsigned char ch = static_cast<unsigned char>(text[i]);
            uint32_t nib = 0u;
            if (ch >= '0' && ch <= '9')
                nib = static_cast<uint32_t>(ch - '0');
            else if (ch >= 'a' && ch <= 'f')
                nib = static_cast<uint32_t>(10u + (ch - 'a'));
            else if (ch >= 'A' && ch <= 'F')
                nib = static_cast<uint32_t>(10u + (ch - 'A'));
            else
                return {HashParseKind::invalid, 0u};
            value = (value << 4u) | nib;
        }
        return {HashParseKind::ok, value};
    }
    for (unsigned char ch : text) {
        if (ch == 0u)
            return {HashParseKind::invalid, 0u};
    }
    return {HashParseKind::ok, joaat32_lower(text)};
}

[[nodiscard]] inline float sanitize_unit_float(float value, float fallback, float lo, float hi) noexcept
{
    if (!std::isfinite(value))
        return fallback;
    return std::clamp(value, lo, hi);
}

[[nodiscard]] inline float sanitize_blend_duration_sec(float value,
                                                       float fallback_sec = kDefaultBlendDurationSec) noexcept
{
    if (!std::isfinite(value))
        return fallback_sec;
    const float mag = std::fabs(value);
    if (mag > 1.0f)
        return 1.0f / std::min(mag, kMaxLegacyBlendRate);
    return mag;
}

[[nodiscard]] inline ScriptedAnimParams build_scripted_anim_params(uint32_t dict_hash, uint32_t clip_hash,
                                                                   const AnimPlayOptions& opts) noexcept
{
    ScriptedAnimParams params{};
    params.anim_dict_hash = dict_hash;
    params.anim_clip_hash = clip_hash;
    params.start_phase = sanitize_unit_float(opts.start_phase, 0.0f, 0.0f, 1.0f);
    params.playback_rate = sanitize_unit_float(opts.rate, 1.0f, 0.05f, 8.0f);
    params.weight = sanitize_unit_float(opts.weight, 1.0f, 0.0f, 1.0f);
    params.filter_hash = opts.filter_hash_lo;
    params.blend_in_duration = sanitize_blend_duration_sec(opts.blend_in);
    params.blend_out_duration = sanitize_blend_duration_sec(opts.blend_out);
    params.duration_ms = opts.duration_ms;
    uint64_t flags = opts.extra_flags;
    if (opts.loop)
        flags |= kFlagLoop;
    if (opts.hold_last_frame)
        flags |= kFlagHoldLastFrame;
    if (opts.upper_body)
        flags |= kFlagUpperBody;
    if (opts.secondary)
        flags |= kFlagSecondary;
    if (opts.additive)
        flags |= kFlagAdditive;
    if (opts.block_ik)
        flags |= kFlagBlockIk;
    params.anim_flags = flags;
    params.secondary_flags = opts.secondary_flags;
    params.ik_control_flags = opts.ik_flags;
    params.blend_in_override = -1.0f;
    params.initial_pos[0] = std::isfinite(opts.pos[0]) ? opts.pos[0] : 0.0f;
    params.initial_pos[1] = std::isfinite(opts.pos[1]) ? opts.pos[1] : 0.0f;
    params.initial_pos[2] = std::isfinite(opts.pos[2]) ? opts.pos[2] : 0.0f;
    params.initial_rot[0] = std::isfinite(opts.rot[0]) ? opts.rot[0] : 0.0f;
    params.initial_rot[1] = std::isfinite(opts.rot[1]) ? opts.rot[1] : 0.0f;
    params.initial_rot[2] = std::isfinite(opts.rot[2]) ? opts.rot[2] : 0.0f;
    return params;
}

[[nodiscard]] bool parse_custom_anim_json(std::string_view json, CustomAnimAsset& out) noexcept;
[[nodiscard]] bool parse_custom_anim_array_json(std::string_view json, std::vector<CustomAnimAsset>& out) noexcept;

// One vise.vfs.anim_registered object. Malformed payloads leave the catalog unchanged.
bool ingest_registered_payload(std::string_view json) noexcept;
void clear_custom_catalog() noexcept;
[[nodiscard]] std::vector<CustomAnimAsset> list_custom_assets();

// Mounted .mrf network defs from the vise-vfs catalog and anim_registered events.
[[nodiscard]] std::vector<CustomAnimAsset> list_network_defs();
// `match_name` compares `name` to the asset name, ASCII case-insensitive.
// A hash match on hash32 always counts, including hash 0.
[[nodiscard]] bool has_network_def(uint32_t hash, std::string_view name, bool match_name);
// First mounted network_def whose hash32 or published name_hash equals `hash`,
// or whose name matches when `match_name` is set. The mounted set is capped,
// so this is a direct scan of that set. A miss leaves `out` unchanged.
[[nodiscard]] bool find_network_def(uint32_t hash, std::string_view name, bool match_name,
                                    CustomAnimAsset& out);

void pump_pending_plays(vise::Host& host, AnimScriptResources& resources, double dt) noexcept;
void release_script_anims(vise::Host& host, AnimScriptResources& resources) noexcept;
void cancel_pending_for_entity(AnimScriptResources& resources, vise::NativeHandle entity) noexcept;
bool track_owned_dict(AnimScriptResources& resources, uint32_t dict_hash) noexcept;
bool untrack_owned_dict(AnimScriptResources& resources, uint32_t dict_hash) noexcept;

[[nodiscard]] bool natives_ready(const vise::Host& host) noexcept;
[[nodiscard]] bool native_request_dict(vise::Host& host, uint32_t dict_hash) noexcept;
[[nodiscard]] bool native_has_dict_loaded(vise::Host& host, uint32_t dict_hash, bool& loaded) noexcept;
[[nodiscard]] bool native_remove_dict(vise::Host& host, uint32_t dict_hash) noexcept;
[[nodiscard]] bool native_dict_exists(vise::Host& host, uint32_t dict_hash, bool& exists) noexcept;
[[nodiscard]] bool native_play(vise::Host& host, vise::NativeHandle entity, const ScriptedAnimParams& params) noexcept;
[[nodiscard]] bool native_stop_task(vise::Host& host, vise::NativeHandle entity, uint32_t dict_hash,
                                    uint32_t clip_hash, float blend_out) noexcept;
[[nodiscard]] bool native_stop_playback(vise::Host& host, vise::NativeHandle entity, bool secondary) noexcept;
[[nodiscard]] bool native_is_playing(vise::Host& host, vise::NativeHandle entity, uint32_t dict_hash,
                                     uint32_t clip_hash, int32_t task_flag, bool& playing) noexcept;

[[nodiscard]] bool native_send_signal(vise::Host& host, vise::NativeHandle ped, uint32_t signal) noexcept;
[[nodiscard]] bool native_trigger_blackboard_event(vise::Host& host, vise::NativeHandle ped,
                                                   uint32_t event_hash) noexcept;
[[nodiscard]] bool native_set_blackboard_bool(vise::Host& host, vise::NativeHandle ped, uint32_t key,
                                               bool value, int32_t scope) noexcept;
[[nodiscard]] bool native_set_blackboard_float(vise::Host& host, vise::NativeHandle ped, uint32_t key,
                                                float value, int32_t scope) noexcept;
[[nodiscard]] bool native_set_blackboard_int(vise::Host& host, vise::NativeHandle ped, uint32_t key,
                                              int32_t value, int32_t scope) noexcept;
[[nodiscard]] bool native_set_blackboard_hash(vise::Host& host, vise::NativeHandle ped, uint32_t key,
                                               uint32_t value, int32_t scope) noexcept;
[[nodiscard]] bool native_get_blackboard_bool(vise::Host& host, vise::NativeHandle ped, uint32_t key,
                                               bool& out) noexcept;
[[nodiscard]] bool native_get_blackboard_float(vise::Host& host, vise::NativeHandle ped, uint32_t key,
                                                float& out) noexcept;
[[nodiscard]] bool native_get_blackboard_int(vise::Host& host, vise::NativeHandle ped, uint32_t key,
                                              int32_t& out) noexcept;
[[nodiscard]] bool native_get_blackboard_hash(vise::Host& host, vise::NativeHandle ped, uint32_t key,
                                               uint32_t& out) noexcept;
[[nodiscard]] bool native_request_transition(vise::Host& host, vise::NativeHandle ped, uint32_t state,
                                             bool p3, bool& accepted) noexcept;

} // namespace vise::luau::anim
