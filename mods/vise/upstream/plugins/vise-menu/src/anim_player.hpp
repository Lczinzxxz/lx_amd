#pragma once

#include "natives.hpp"

#include <algorithm>
#include <array>
#include <cctype>
#include <cmath>
#include <cstddef>
#include <cstdint>
#include <string>
#include <string_view>
#include <utility>
#include <vector>

namespace vise_menu::anims {

// Binary-verified VI 1.0.2.1 ScriptedAnimParams layout for
// TASK::PLAY_ENTITY_SCRIPTED_ANIM (0xB818030E885E113A -> 0x044F2930 -> 0x04A4E870).
// Zero GC type-header check: safe to pass from raw C++ stack/member memory.
struct alignas(16) ScriptedAnimParams {
    uint64_t header = 0u;              // +0x00: reserved 8-byte header (unread)
    uint32_t anim_dict_hash = 0u;      // +0x08: JOAAT32 anim dict hash ([r14+0x70])
    uint32_t anim_clip_hash = 0u;      // +0x0C: JOAAT32 anim clip hash ([r14+0x74])
    float    start_phase = 0.0f;       // +0x10: initial phase [0..1] ([r14+0x78], SetPhase)
    float    playback_rate = 1.0f;     // +0x14: speed multiplier ([r14+0x7C], SetRate)
    float    weight = 1.0f;            // +0x18: blend weight [0..1] ([r14+0x94])
    uint32_t filter_hash = 0u;         // +0x1C: JOAAT32 bone/frame filter hash ([r14+0xC0], SetFilter)
    float    blend_in_duration = 0.25f;// +0x20: blend-in duration in seconds ([task+0xA94]/[r14+0xDC])
    float    blend_out_duration = 0.25f;// +0x24: blend-out duration in seconds ([task+0xA98]/[r14+0xFC])
    int32_t  duration_ms = -1;         // +0x28: duration in ms (-1 = full/loop, [r14+0x1A0])
    uint8_t  pad_2c[0x0C]{};           // +0x2C..+0x37: sync/time flags ([r14+0x1C4]) & extra flags ([task+0x518])
    uint64_t anim_flags = 0u;          // +0x38: eAnimFlags 64-bit bitfield ([task+0x500])
    uint64_t secondary_flags = 0u;     // +0x40: secondary anim flags ([task+0x510])
    uint64_t ik_control_flags = 0u;    // +0x48: eIkControlFlags 64-bit bitfield ([task+0x508])
    float    blend_in_override = -1.0f;// +0x50: [task+0xAA0]; <0 lets State 0 (0x0111638E) use +0x20
    uint32_t pad_54 = 0u;              // +0x54: [task+0xAF8]
    float    initial_pos[3]{};         // +0x58: optional world position
    uint32_t pad_64 = 0u;              // +0x64
    float    initial_rot[3]{};         // +0x68: optional world rotation (degrees)
    uint32_t pad_74 = 0u;              // +0x74
    uint32_t facial_clip_hash = 0u;    // +0x78: optional facial clip hash ([r14+0x19C])
    uint32_t pad_7c[3]{};              // +0x7C..+0x87 (+0x7C -> [r14+0x188])
    uint8_t  b_flag = 0u;              // +0x88: b_use_clip_set (0 = anim dict mode, 1 = clip set mode)
    uint8_t  pad_89[7]{};              // +0x89..+0x8F
};

static_assert(sizeof(ScriptedAnimParams) == 0x90u, "ScriptedAnimParams must be 0x90 bytes");
static_assert(alignof(ScriptedAnimParams) == 16u);
static_assert(offsetof(ScriptedAnimParams, header)             == 0x00u);
static_assert(offsetof(ScriptedAnimParams, anim_dict_hash)     == 0x08u);
static_assert(offsetof(ScriptedAnimParams, anim_clip_hash)     == 0x0Cu);
static_assert(offsetof(ScriptedAnimParams, start_phase)        == 0x10u);
static_assert(offsetof(ScriptedAnimParams, playback_rate)      == 0x14u);
static_assert(offsetof(ScriptedAnimParams, weight)             == 0x18u);
static_assert(offsetof(ScriptedAnimParams, filter_hash)        == 0x1Cu);
static_assert(offsetof(ScriptedAnimParams, blend_in_duration)  == 0x20u);
static_assert(offsetof(ScriptedAnimParams, blend_out_duration) == 0x24u);
static_assert(offsetof(ScriptedAnimParams, duration_ms)        == 0x28u);
static_assert(offsetof(ScriptedAnimParams, anim_flags)         == 0x38u);
static_assert(offsetof(ScriptedAnimParams, secondary_flags)    == 0x40u);
static_assert(offsetof(ScriptedAnimParams, ik_control_flags)   == 0x48u);
static_assert(offsetof(ScriptedAnimParams, blend_in_override)  == 0x50u);
static_assert(offsetof(ScriptedAnimParams, initial_pos)        == 0x58u);
static_assert(offsetof(ScriptedAnimParams, initial_rot)        == 0x68u);
static_assert(offsetof(ScriptedAnimParams, facial_clip_hash)   == 0x78u);
static_assert(offsetof(ScriptedAnimParams, b_flag)             == 0x88u);

// Standard RAGE eAnimFlags bit positions for ScriptedAnimParams+0x38.
inline constexpr uint64_t kAnimFlagLoop          = 1ULL << 0u; // Repeat animation continuously
inline constexpr uint64_t kAnimFlagHoldLastFrame = 1ULL << 1u; // Hold final pose when clip ends
inline constexpr uint64_t kAnimFlagUpperBody     = 1ULL << 4u; // Restrict animation to upper body
inline constexpr uint64_t kAnimFlagSecondary     = 1ULL << 5u; // Play on secondary slot (allows walking/movement)

inline constexpr float  kMinPlaybackRate = 0.25f;
inline constexpr float  kMaxPlaybackRate = 2.50f;
inline constexpr float  kDefaultBlendDurationSec = 0.25f;
inline constexpr float  kMaxLegacyBlendRate = 32.0f;
inline constexpr double kAnimDictLoadTimeoutSec = 5.0;
inline constexpr double kAnimStartTimeoutSec = 2.0;

struct AnimPlaybackOptions {
    bool  loop = true;
    bool  hold_last_frame = false;
    bool  upper_body = false;
    bool  movable = false;
    bool  play_enter_anim = true;
    bool  use_at_position = false;
    float playback_rate = 1.0f;
    // Values in [0..1] are durations in seconds; legacy V delta rates > 1.0 (e.g. 4.0) convert via 1/rate.
    float blend_in = 4.0f;
    float blend_out = 4.0f;
};

[[nodiscard]] inline float sanitize_playback_rate(float rate) noexcept {
    if (!std::isfinite(rate)) {
        return 1.0f;
    }
    return std::clamp(rate, kMinPlaybackRate, kMaxPlaybackRate);
}

[[nodiscard]] inline float sanitize_blend_duration_sec(float value, float fallback_sec = kDefaultBlendDurationSec) noexcept {
    if (!std::isfinite(value)) {
        return fallback_sec;
    }
    const float mag = std::fabs(value);
    if (mag > 1.0f) {
        return 1.0f / std::min(mag, kMaxLegacyBlendRate);
    }
    return mag;
}

[[nodiscard]] constexpr uint64_t compute_anim_flags(const AnimPlaybackOptions& opts) noexcept {
    uint64_t flags = 0u;
    if (opts.loop) {
        flags |= kAnimFlagLoop;
    }
    if (opts.hold_last_frame) {
        flags |= kAnimFlagHoldLastFrame;
    }
    if (opts.upper_body) {
        flags |= kAnimFlagUpperBody;
    }
    if (opts.movable) {
        flags |= kAnimFlagSecondary;
    }
    return flags;
}

[[nodiscard]] inline ScriptedAnimParams build_scripted_anim_params(
    uint32_t dict_hash,
    uint32_t clip_hash,
    const AnimPlaybackOptions& opts,
    vise::Vec3 pos = {},
    vise::Vec3 rot_deg = {}) noexcept {
    ScriptedAnimParams p{};
    p.anim_dict_hash = dict_hash;
    p.anim_clip_hash = clip_hash;
    p.start_phase = 0.0f;
    p.playback_rate = sanitize_playback_rate(opts.playback_rate);
    p.weight = 1.0f;
    p.filter_hash = 0u;
    p.blend_in_duration = sanitize_blend_duration_sec(opts.blend_in);
    p.blend_out_duration = sanitize_blend_duration_sec(opts.blend_out);
    p.duration_ms = -1;
    p.anim_flags = compute_anim_flags(opts);
    p.secondary_flags = opts.movable ? 1ULL : 0ULL;
    p.ik_control_flags = 0u;
    p.blend_in_override = -1.0f;
    p.initial_pos[0] = pos.x;
    p.initial_pos[1] = pos.y;
    p.initial_pos[2] = pos.z;
    p.initial_rot[0] = rot_deg.x;
    p.initial_rot[1] = rot_deg.y;
    p.initial_rot[2] = rot_deg.z;
    return p;
}

// Parses a 32-bit JOAAT hash from either "0xHEX" (exact u32) or a plaintext name via joaat32().
[[nodiscard]] inline bool parse_hash_or_name_u32(std::string_view raw, uint32_t& out_hash) noexcept {
    std::size_t start = 0u;
    std::size_t end = raw.size();
    while (start < end && std::isspace(static_cast<unsigned char>(raw[start]))) {
        ++start;
    }
    while (end > start && std::isspace(static_cast<unsigned char>(raw[end - 1u]))) {
        --end;
    }
    if (start >= end) {
        out_hash = 0u;
        return false;
    }
    const std::string_view trimmed = raw.substr(start, end - start);
    if (trimmed.size() >= 3u && trimmed[0] == '0' && (trimmed[1] == 'x' || trimmed[1] == 'X')) {
        uint64_t acc = 0u;
        for (std::size_t i = 2u; i < trimmed.size(); ++i) {
            const unsigned char ch = static_cast<unsigned char>(trimmed[i]);
            uint32_t nib = 0u;
            if (ch >= '0' && ch <= '9') {
                nib = static_cast<uint32_t>(ch - '0');
            } else if (ch >= 'a' && ch <= 'f') {
                nib = static_cast<uint32_t>(10 + (ch - 'a'));
            } else if (ch >= 'A' && ch <= 'F') {
                nib = static_cast<uint32_t>(10 + (ch - 'A'));
            } else {
                out_hash = 0u;
                return false;
            }
            acc = (acc << 4u) | nib;
            if (acc > 0xFFFFFFFFULL) {
                out_hash = 0u;
                return false;
            }
        }
        out_hash = static_cast<uint32_t>(acc);
        return out_hash != 0u;
    }
    out_hash = natives::joaat32(trimmed);
    return out_hash != 0u;
}

// ---------------------------------------------------------------------------
// Async Anim Dict Request State Machine (STREAMING::REQUEST_ANIM_DICT -> PLAY_ENTITY_SCRIPTED_ANIM)
// ---------------------------------------------------------------------------
enum class AnimRequestPhase {
    Idle,
    WaitingDict,
    WaitingPlayback,
    Playing,
    TimedOut,
    PlaybackFailed,
};

struct AnimRequestState {
    AnimRequestPhase phase = AnimRequestPhase::Idle;
    uint32_t dict_hash = 0u;
    uint32_t clip_hash = 0u;
    std::string dict_label;
    std::string clip_label;
    AnimPlaybackOptions opts{};
    double elapsed_sec = 0.0;
    bool dict_requested = false;
    vise::NativeHandle ped{};
};

enum class AnimTickOutcome {
    NoChange,
    DictMissing,
    StartedPlaying,
    TimedOut,
    PlaybackFailed,
};

inline void release_anim_dict(AnimRequestState& st, auto&& remove_dict) {
    if (st.dict_requested) {
        remove_dict(st.dict_hash);
        st.dict_requested = false;
    }
}

template <typename DictLoadedFn, typename LaunchFn, typename PlayingFn, typename RemoveDictFn>
[[nodiscard]] inline AnimTickOutcome advance_anim_request_tick_impl(
    AnimRequestState& st,
    double dt_sec,
    DictLoadedFn&& is_dict_loaded,
    LaunchFn&& launch_anim,
    PlayingFn&& is_playing,
    RemoveDictFn&& remove_dict,
    double timeout_sec = kAnimDictLoadTimeoutSec) {
    const double safe_dt = (std::isfinite(dt_sec) && dt_sec > 0.0) ? dt_sec : 0.0;
    if (st.phase == AnimRequestPhase::WaitingDict) {
        st.elapsed_sec += safe_dt;
        if (is_dict_loaded(st.dict_hash)) {
            if (launch_anim(st.dict_hash, st.clip_hash, st.opts)) {
                st.phase = AnimRequestPhase::WaitingPlayback;
                st.elapsed_sec = 0.0;
                return AnimTickOutcome::NoChange;
            }
            st.phase = AnimRequestPhase::PlaybackFailed;
        } else if (st.elapsed_sec >= timeout_sec) {
            release_anim_dict(st, remove_dict);
            st.phase = AnimRequestPhase::TimedOut;
            return AnimTickOutcome::TimedOut;
        }
    } else if (st.phase == AnimRequestPhase::WaitingPlayback) {
        if (is_playing(st.dict_hash, st.clip_hash)) {
            st.phase = AnimRequestPhase::Playing;
            return AnimTickOutcome::StartedPlaying;
        }
        st.elapsed_sec += safe_dt;
        if (st.elapsed_sec >= kAnimStartTimeoutSec) {
            st.phase = AnimRequestPhase::PlaybackFailed;
        }
    }
    if (st.phase == AnimRequestPhase::PlaybackFailed && st.dict_requested) {
        return AnimTickOutcome::PlaybackFailed;
    }
    return AnimTickOutcome::NoChange;
}

template <typename DictLoadedFn, typename LaunchFn, typename PlayingFn, typename RemoveDictFn>
[[nodiscard]] inline AnimTickOutcome advance_anim_request_tick(
    AnimRequestState& st,
    double dt_sec,
    DictLoadedFn&& is_dict_loaded,
    LaunchFn&& launch_anim,
    PlayingFn&& is_playing,
    RemoveDictFn&& remove_dict,
    double timeout_sec = kAnimDictLoadTimeoutSec) {
    const AnimTickOutcome outcome = advance_anim_request_tick_impl(
        st, dt_sec, std::forward<DictLoadedFn>(is_dict_loaded), std::forward<LaunchFn>(launch_anim),
        std::forward<PlayingFn>(is_playing), remove_dict, timeout_sec);
    if (outcome == AnimTickOutcome::PlaybackFailed) {
        release_anim_dict(st, remove_dict);
    }
    return outcome;
}

template <typename DictLoadedFn, typename LaunchFn, typename PlayingFn, typename RemoveDictFn, typename StopFn>
[[nodiscard]] inline AnimTickOutcome advance_anim_request_tick(
    AnimRequestState& st,
    double dt_sec,
    DictLoadedFn&& is_dict_loaded,
    LaunchFn&& launch_anim,
    PlayingFn&& is_playing,
    RemoveDictFn&& remove_dict,
    StopFn&& stop_playback,
    double timeout_sec = kAnimDictLoadTimeoutSec) {
    const AnimTickOutcome outcome = advance_anim_request_tick_impl(
        st, dt_sec, std::forward<DictLoadedFn>(is_dict_loaded), std::forward<LaunchFn>(launch_anim),
        std::forward<PlayingFn>(is_playing), remove_dict, timeout_sec);
    if (outcome == AnimTickOutcome::PlaybackFailed) {
        stop_playback(st);
        release_anim_dict(st, remove_dict);
    }
    return outcome;
}

template <typename DictExistsFn, typename RequestDictFn, typename RemoveDictFn>
[[nodiscard]] inline AnimTickOutcome begin_anim_dict_request(
    AnimRequestState& st,
    uint32_t dict_hash,
    uint32_t clip_hash,
    std::string dict_label,
    std::string clip_label,
    const AnimPlaybackOptions& opts,
    DictExistsFn&& dict_exists,
    RequestDictFn&& request_dict,
    RemoveDictFn&& remove_dict) {
    if (dict_hash == 0u || clip_hash == 0u || !dict_exists(dict_hash)) {
        return AnimTickOutcome::DictMissing;
    }
    if (st.dict_hash != dict_hash) {
        release_anim_dict(st, remove_dict);
    }
    if (!st.dict_requested) {
        request_dict(dict_hash);
        st.dict_requested = true;
    }
    st.dict_hash = dict_hash;
    st.clip_hash = clip_hash;
    st.dict_label = std::move(dict_label);
    st.clip_label = std::move(clip_label);
    st.opts = opts;
    st.elapsed_sec = 0.0;
    st.phase = AnimRequestPhase::WaitingDict;
    return AnimTickOutcome::NoChange;
}

template <typename DictExistsFn, typename RequestDictFn, typename RemoveDictFn, typename StopFn>
[[nodiscard]] inline AnimTickOutcome begin_anim_dict_request(
    AnimRequestState& st,
    uint32_t dict_hash,
    uint32_t clip_hash,
    std::string dict_label,
    std::string clip_label,
    const AnimPlaybackOptions& opts,
    DictExistsFn&& dict_exists,
    RequestDictFn&& request_dict,
    RemoveDictFn&& remove_dict,
    StopFn&& stop_playback) {
    if (st.phase == AnimRequestPhase::WaitingPlayback || st.phase == AnimRequestPhase::Playing) {
        stop_playback(st);
    }
    return begin_anim_dict_request(
        st, dict_hash, clip_hash, std::move(dict_label), std::move(clip_label), opts,
        std::forward<DictExistsFn>(dict_exists), std::forward<RequestDictFn>(request_dict),
        std::forward<RemoveDictFn>(remove_dict));
}

// Live native wrapper: stops any active scripted anim + scenario and unloads requested dict.
inline void stop_active_animation(const natives::Invoker& inv,
                                  vise::NativeHandle ped,
                                  AnimRequestState& st) noexcept {
    if (inv.ready() && ped.valid()) {
        if ((st.phase == AnimRequestPhase::Playing || st.phase == AnimRequestPhase::WaitingPlayback ||
             st.phase == AnimRequestPhase::PlaybackFailed) &&
            st.dict_hash != 0u && st.clip_hash != 0u) {
            inv.call<void>(natives::hash::STOP_ANIM_TASK, ped, st.dict_hash, st.clip_hash, -4.0f);
            inv.call<void>(natives::hash::STOP_ENTITY_ANIM, ped, st.dict_hash, st.clip_hash, -4.0f);
        }
        // TASK::STOP_ANIM_PLAYBACK skips cell +0x10 (always pass 0).
        inv.call<void>(natives::hash::STOP_ANIM_PLAYBACK, ped, uint64_t{0}, false);
        inv.call<void>(natives::hash::STOP_ANIM_PLAYBACK, ped, uint64_t{0}, true);
        inv.call<void>(natives::hash::CLEAR_PED_TASKS_IMMEDIATELY, ped, false, false);
    }
    if (inv.ready() && st.dict_requested && st.dict_hash != 0u) {
        inv.call<void>(natives::hash::REMOVE_ANIM_DICT, st.dict_hash);
    }
    st.dict_requested = false;
    st.phase = AnimRequestPhase::Idle;
    st.elapsed_sec = 0.0;
}

// ---------------------------------------------------------------------------
// Curated 100% Live-Registry-Verified 1.0.2.1 Animation Presets
// Every scenario hash below is verified against VI 1.0.2.1's scenario
// registry (also present in scenario_catalog.hpp) and plays authentic RAGE 9
// animations with props and seamless loops on Jason, Lucia, and morphed peds.
// ---------------------------------------------------------------------------
struct CuratedAnimCategory {
    const char* id;
    const char* label;
    const char* subtitle;
    const char* description;
};

struct CuratedAnimPreset {
    const char* id;
    const char* display_name;
    const char* category_id;
    const char* raw_key;
    uint32_t    scenario_hash;
    const char* tag;
};

inline constexpr std::array<CuratedAnimCategory, 7> kCuratedAnimCategories = {{
    {"anim_cat_dance",   "Dance & Party",           "DANCE & PARTY",   "Club, hip-hop, techno, rock, twerk, and DJ booth dances."},
    {"anim_cat_sit",     "Sit & Relax",             "SIT & RELAX",     "Chair, bench, barstool, curb, ground, recliner, and lounging."},
    {"anim_cat_smoke",   "Smoke & Drink",           "SMOKE & DRINK",   "Smoking, blunt, rolling cigarettes, bar drinks, and drunk poses."},
    {"anim_cat_lean",    "Lean & Casual",           "LEAN & CASUAL",   "Wall, railing, bar, counter leans, arms crossed, and idle wait."},
    {"anim_cat_phone",   "Phone & Tech",            "PHONE & TECH",    "Cellphone calls, texting, selfies, camera, laptop, and tablet."},
    {"anim_cat_workout", "Workouts & Exercises",    "WORKOUTS",        "Pushups, situps, plank, stretching, curls, deadlifts, and gym."},
    {"anim_cat_combat",  "Combat, Guard & Gestures","COMBAT & GUARD",  "Armed/unarmed guard stances, patrol, cheer, map, and binoculars."},
}};

inline constexpr std::array<CuratedAnimPreset, 48> kCuratedAnimPresets = {{
    // Dance & Party (8)
    {"dance_hiphop_high",  "Dance: Hip-Hop (High Energy)",  "anim_cat_dance", "stand_dance_hiphop_high",             0xA9227024u, "DANCE"},
    {"dance_hiphop_med",   "Dance: Hip-Hop (Medium)",       "anim_cat_dance", "stand_dance_hiphop_med",              0x2D4B22B4u, "DANCE"},
    {"dance_hiphop_sexy",  "Dance: Hip-Hop (Sexy)",         "anim_cat_dance", "stand_dance_hiphop_sexy_high",        0xCB4A4E11u, "DANCE"},
    {"dance_techno_high",  "Dance: Techno (High Energy)",   "anim_cat_dance", "stand_dance_techno_high",             0xAF92DD46u, "DANCE"},
    {"dance_techno_hands", "Dance: Techno (Hands in Air)",  "anim_cat_dance", "stand_dance_techno_handsinair_high",  0xC3ED327Fu, "DANCE"},
    {"dance_rock_high",    "Dance: Rock (High Energy)",     "anim_cat_dance", "stand_dance_rock_high",               0x7801796Bu, "DANCE"},
    {"dance_twerk_stage",  "Dance: Stage Twerk",            "anim_cat_dance", "lean_stage_dance_twerk",              0xBEB35F78u, "DANCE"},
    {"dance_dj_hiphop",    "DJ Booth: Hip-Hop Set",         "anim_cat_dance", "prop_djbooth_hiphop",                 0xF0B1025Bu, "DJ"},

    // Sit & Relax (7)
    {"sit_chair",          "Sit: Chair",                    "anim_cat_sit",   "sit_chair",                           0xCE2530B4u, "SIT"},
    {"sit_armchair",       "Sit: Armchair Recliner",        "anim_cat_sit",   "sit_armchair_recliner",               0x3F7716ADu, "SIT"},
    {"sit_barstool",       "Sit: Barstool",                 "anim_cat_sit",   "sit_barstool",                        0x1A751DE6u, "SIT"},
    {"sit_bench",          "Sit: Park Bench",               "anim_cat_sit",   "sit_bench",                           0x4867E9C3u, "SIT"},
    {"sit_curb",           "Sit: Street Curb",              "anim_cat_sit",   "sit_curb",                            0x780C425Au, "SIT"},
    {"sit_ground",         "Sit: Ground",                   "anim_cat_sit",   "sit_ground",                          0x74A70E3Au, "SIT"},
    {"sit_sunbathe",       "Lounge: Sunbathe Face Up",      "anim_cat_sit",   "lying_ground_sunbathe_faceup",        0xB8843E57u, "LOUNGE"},

    // Smoke & Drink (7)
    {"smoke_stand",        "Smoke: Standing",               "anim_cat_smoke", "stand_smoke",                         0x53C5566Fu, "SMOKE"},
    {"smoke_blunt",        "Smoke: Blunt (Hip-Hop)",        "anim_cat_smoke", "stand_smoke_blunt_hiphop",            0xE6A22895u, "SMOKE"},
    {"smoke_lean_wall",    "Smoke: Lean Against Wall",      "anim_cat_smoke", "lean_wall_back_smoke",                0x4226A092u, "SMOKE"},
    {"smoke_chair_roll",   "Smoke: Roll Cigarette (Sit)",   "anim_cat_smoke", "sit_chair_rollcigarette",             0xAF47382Du, "SMOKE"},
    {"drink_stand",        "Drink: Standing",               "anim_cat_smoke", "stand_drink",                         0x68AA60CBu, "DRINK"},
    {"drink_drunk",        "Drink: Drunk Sway",             "anim_cat_smoke", "stand_drink_drunk",                   0x3F43F172u, "DRINK"},
    {"drink_cocktail",     "Drink: Cocktail Glass (Sit)",   "anim_cat_smoke", "sit_chair_drink_cocktailglass_posh",  0x5CA8AF8Cu, "DRINK"},

    // Lean & Casual (6)
    {"lean_wall_back",     "Lean: Back on Wall",            "anim_cat_lean",  "lean_wall_back",                      0xC5B2C76Au, "LEAN"},
    {"lean_wall_left",     "Lean: Left Shoulder on Wall",   "anim_cat_lean",  "lean_wall_onleft",                    0x8B90CC21u, "LEAN"},
    {"lean_bar_front",     "Lean: Bar Counter Front",       "anim_cat_lean",  "lean_bar_front",                      0x22244739u, "LEAN"},
    {"lean_railing_front", "Lean: Railing Overlook",        "anim_cat_lean",  "lean_railing_front",                  0xE947F606u, "LEAN"},
    {"stand_arms_crossed", "Stand: Arms Crossed",           "anim_cat_lean",  "stand_armscrossed",                   0x240964F6u, "IDLE"},
    {"stand_wait",         "Stand: Casual Wait",            "anim_cat_lean",  "stand_wait",                          0xC6315488u, "IDLE"},

    // Phone & Tech (6)
    {"phone_stand",        "Phone: Standing Browse",        "anim_cat_phone", "stand_cellphone",                     0xA98783F1u, "PHONE"},
    {"phone_selfie",       "Phone: Take Selfie",            "anim_cat_phone", "stand_cellphone_camera_selfie",       0x966B6182u, "PHONE"},
    {"phone_camera",       "Phone: Snap Photo",             "anim_cat_phone", "stand_cellphone_camera",              0xF7356024u, "PHONE"},
    {"phone_text_counter", "Phone: Texting at Counter",     "anim_cat_phone", "lean_counter_texting",                0xBCD362C5u, "PHONE"},
    {"tech_laptop_sit",    "Tech: Laptop (Seated)",         "anim_cat_phone", "sit_chair_laptop",                    0xCA2CBE6Eu, "TECH"},
    {"tech_photograph",    "Camera: Kneel Photograph",      "anim_cat_phone", "kneel_photograph",                    0x90DADCF6u, "CAMERA"},

    // Workouts & Exercises (7)
    {"work_pushups",       "Workout: Ground Pushups",       "anim_cat_workout","kneel_pushups_ground",               0x3C488CD6u, "GYM"},
    {"work_situps",        "Workout: Ground Situps",        "anim_cat_workout","lying_ground_situps",                0x30CF8238u, "GYM"},
    {"work_plank",         "Workout: Core Plank",           "anim_cat_workout","lying_plank",                        0x79245B1Cu, "GYM"},
    {"work_crunches",      "Workout: Bicycle Crunches",     "anim_cat_workout","lying_ground_bicyclecrunches",       0xCA0D442Au, "GYM"},
    {"work_stretch",       "Workout: Full Stretch",         "anim_cat_workout","stand_stretch",                      0x65591ABBu, "GYM"},
    {"work_bicep_curls",   "Workout: Barbell Bicep Curls",  "anim_cat_workout","stand_barbell_bicepcurls",           0xF468EA13u, "GYM"},
    {"work_deadlift",      "Workout: Barbell Deadlift",     "anim_cat_workout","stand_barbell_deadlift",             0xF923C1BBu, "GYM"},

    // Combat, Guard & Gestures (7)
    {"combat_guard_rifle", "Combat: Guard Rifle Stance",    "anim_cat_combat", "stand_guard_rifle",                  0x8FB274F4u, "GUARD"},
    {"combat_guard_unarm", "Combat: Guard Unarmed Stance",  "anim_cat_combat", "stand_guard_unarmed",                0xAD5C9085u, "GUARD"},
    {"combat_police",      "Combat: Police Guard",          "anim_cat_combat", "stand_police_guard",                 0x797321EBu, "GUARD"},
    {"combat_patrol",      "Combat: Military Patrol",       "anim_cat_combat", "stand_patrol_military",              0x002EFCE3u, "GUARD"},
    {"gesture_cheer",      "Gesture: Cheer / Celebrate",    "anim_cat_combat", "stand_cheer",                        0x739EC644u, "EMOTE"},
    {"gesture_binoculars", "Recon: Binoculars",             "anim_cat_combat", "stand_binoculars",                   0x9DFF1839u, "RECON"},
    {"gesture_check_map",  "Recon: Check Map",              "anim_cat_combat", "stand_checkmap",                     0xE7FE060Bu, "RECON"},
}};

[[nodiscard]] inline bool matches_anim_filter(const CuratedAnimPreset& preset,
                                              std::string_view query) noexcept {
    if (query.empty()) {
        return true;
    }
    auto contains_ci = [](std::string_view hay, std::string_view needle) noexcept -> bool {
        if (needle.size() > hay.size()) {
            return false;
        }
        for (std::size_t i = 0u; i + needle.size() <= hay.size(); ++i) {
            bool ok = true;
            for (std::size_t j = 0u; j < needle.size(); ++j) {
                const unsigned char a = static_cast<unsigned char>(hay[i + j]);
                const unsigned char b = static_cast<unsigned char>(needle[j]);
                if (std::tolower(a) != std::tolower(b)) {
                    ok = false;
                    break;
                }
            }
            if (ok) {
                return true;
            }
        }
        return false;
    };
    return contains_ci(preset.display_name, query) ||
           contains_ci(preset.raw_key, query) ||
           contains_ci(preset.tag, query);
}

// Plays a curated 1.0.2.1 scenario animation on `ped` cleanly using verified natives.
inline void play_curated_anim(const natives::Invoker& inv,
                              vise::NativeHandle ped,
                              const CuratedAnimPreset& preset,
                              const AnimPlaybackOptions& opts) noexcept {
    if (!inv.ready() || !ped.valid()) {
        return;
    }
    inv.call<void>(natives::hash::CLEAR_PED_TASKS_IMMEDIATELY, ped, false, false);
    const float hdg = inv.call<float>(natives::hash::GET_ENTITY_HEADING, ped);
    const float safe_hdg = std::isfinite(hdg) ? hdg : 0.0f;
    if (opts.use_at_position) {
        const vise::Vec3 pos = inv.call<vise::Vec3>(natives::hash::GET_ENTITY_COORDS, ped, true);
        inv.call<void>(
            natives::hash::TASK_START_SCENARIO_AT_POSITION,
            ped,
            preset.scenario_hash,
            pos,
            safe_hdg,
            static_cast<int32_t>(-1),
            false,
            true,
            static_cast<uint32_t>(0u),
            -1.0f,
            false);
    } else {
        inv.call<void>(
            natives::hash::TASK_START_SCENARIO_IN_PLACE_HASH,
            ped,
            preset.scenario_hash,
            static_cast<int32_t>(-1),
            opts.play_enter_anim,
            static_cast<uint32_t>(0u),
            safe_hdg,
            false);
    }
}

// Simple in-memory favorite preset ID tracker.
class AnimFavorites {
public:
    bool toggle(const char* preset_id) {
        if (!preset_id || preset_id[0] == '\0') {
            return false;
        }
        const std::string key(preset_id);
        for (auto it = ids_.begin(); it != ids_.end(); ++it) {
            if (*it == key) {
                ids_.erase(it);
                return false;
            }
        }
        ids_.push_back(key);
        return true;
    }

    [[nodiscard]] bool contains(std::string_view preset_id) const noexcept {
        for (const auto& id : ids_) {
            if (id == preset_id) {
                return true;
            }
        }
        return false;
    }

    [[nodiscard]] std::size_t count() const noexcept { return ids_.size(); }
    [[nodiscard]] const std::vector<std::string>& ids() const noexcept { return ids_; }
    void clear() noexcept { ids_.clear(); }

private:
    std::vector<std::string> ids_;
};

} // namespace vise_menu::anims
