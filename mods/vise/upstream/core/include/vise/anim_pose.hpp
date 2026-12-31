#pragma once

// Pose FK override core for the unified skeletal pass at RVA 0x04DA5740
// (VI 1.0.2.1). Script ticks publish an immutable snapshot. The FK thread
// only reads that snapshot and writes frame channels. It never takes a lock
// and never writes the pose-state block the game fills with vmovntps.

#include <vise.h>
#include <vise/game_call.hpp>

#include <chrono>
#include <cstddef>
#include <cstdint>
#include <memory>

namespace vise {

inline constexpr std::uint32_t kPoseFkRva = 0x04DA5740u;
inline constexpr std::size_t kPoseFkPrologueSize = 16u;
// push r15/r14/r13/r12/rsi/rdi/rbp/rbx; sub rsp, 0x128 (first 16 bytes).
inline constexpr std::uint8_t kPoseFkPrologue[kPoseFkPrologueSize] = {
    0x41u, 0x57u, 0x41u, 0x56u, 0x41u, 0x55u, 0x41u, 0x54u,
    0x56u, 0x57u, 0x55u, 0x53u, 0x48u, 0x81u, 0xECu, 0x28u,
};

// True when the first 16 bytes match kPoseFkPrologue. A null pointer, a short
// span, or any differing byte is a mismatch (the hook must not install).
bool pose_fk_prologue_matches(const std::uint8_t* bytes, std::size_t size) noexcept;

// True when `bytes` matches kPoseFkPrologue verbatim OR begins with a
// cooperative >=5-byte entry jump (`E9 rel32`, `FF 25 disp32`, 12-byte
// `48 B8 <u64> FF E0`, or inline 14-byte `FF 25 00 00 00 00 <u64>`) plus
// optional contiguous `90`/`CC` padding with all remaining bytes of
// kPoseFkPrologue intact.
bool pose_fk_prologue_matches_or_chained(const std::uint8_t* bytes, std::size_t size) noexcept;

// xyzw. Canonical form is unit length with w >= 0 (q and -q are the same rotation).
struct PoseQuat {
    float x = 0.0f;
    float y = 0.0f;
    float z = 0.0f;
    float w = 1.0f;
};

struct PoseVec3 {
    float x = 0.0f;
    float y = 0.0f;
    float z = 0.0f;
};

enum class PoseBlend : std::uint8_t { replace = 0, additive = 1 };

// full: every listed bone. upper_body: VISE humanoid preset, bone indices
// [8, 32). Root and legs (0..7) stay on the clip.
enum class PoseMask : std::uint8_t { full = 0, upper_body = 1 };

inline constexpr std::uint32_t kUpperBodyBoneBegin = 8u;
inline constexpr std::uint32_t kUpperBodyBoneEnd = 32u;

inline constexpr bool pose_bone_in_upper_body(std::uint32_t bone) noexcept
{
    return bone >= kUpperBodyBoneBegin && bone < kUpperBodyBoneEnd;
}

// 12-byte channel record consumed by 0x04DA5A80. The float index is the low
// 15 bits; bit 15 is ignored by the game. Bone identity is the record's index
// in the packed array (the FK's running bone counter), not a field in here.
struct ChannelRecord {
    std::uint16_t translation = 0;
    std::uint16_t rotation = 0;
    std::uint16_t scale = 0;
    std::uint16_t unused0 = 0;
    std::uint32_t unused1 = 0;
};

static_assert(sizeof(ChannelRecord) == 12u, "channel record is 12 bytes");

// A packed bone owns three float4 channels. 16 floats leaves room for one
// unused channel without letting a corrupt index define the write window.
inline constexpr std::size_t kPoseFloatsPerBone = 16u;
inline constexpr std::size_t kPoseMaxFrameFloats = 65536u;

inline constexpr std::uint32_t pose_channel_float_index(std::uint16_t packed) noexcept
{
    return static_cast<std::uint32_t>(packed & 0x7FFFu);
}

inline constexpr bool pose_channel_is_shared(std::uint16_t packed) noexcept
{
    return (packed & 0x8000u) != 0u;
}

// Floats an FK apply may write. `readable_floats` is the caller's independent
// bound (how much of `frame` is actually mapped). A channel index does not
// grow that bound: indices past the structural budget or past the readable
// run are ignored, so a cutscene or non-human record cannot aim a write at
// 65536 floats of neighbouring memory.
inline std::size_t pose_fk_frame_span(const ChannelRecord* records,
                                     std::size_t bone_count,
                                     std::size_t readable_floats) noexcept
{
    if (records == nullptr || bone_count == 0u || readable_floats < 4u)
        return 0u;
    if (bone_count > kPoseMaxFrameFloats / kPoseFloatsPerBone)
        bone_count = kPoseMaxFrameFloats / kPoseFloatsPerBone;
    const std::size_t budget = bone_count * kPoseFloatsPerBone;
    std::size_t limit = readable_floats < budget ? readable_floats : budget;
    if (limit > kPoseMaxFrameFloats)
        limit = kPoseMaxFrameFloats;
    std::size_t span = 0u;
    for (std::size_t i = 0u; i < bone_count; ++i) {
        const ChannelRecord& rec = records[i];
        const std::uint16_t packed[3] = {rec.translation, rec.rotation, rec.scale};
        for (const std::uint16_t channel : packed) {
            if (pose_channel_is_shared(channel))
                continue;
            const std::size_t end = static_cast<std::size_t>(pose_channel_float_index(channel)) + 4u;
            if (end <= limit && end > span)
                span = end;
        }
    }
    return span;
}

enum class PoseStatus : std::uint8_t { ok = 0, invalid_argument = 1 };

struct BoneOverride {
    std::uint32_t bone = 0;
    bool write_rotation = false;
    bool write_translation = false;
    bool write_scale = false;
    PoseQuat rotation{};
    PoseVec3 translation{};
    PoseVec3 scale{1.0f, 1.0f, 1.0f};
};

// ttl_ms == 0 keeps the override until clear_ped / clear_owner. A positive
// value expires at `now + ttl_ms` on the steady clock the caller passes in.
struct PoseOverrideDesc {
    std::uint64_t ped = 0;
    std::uint64_t owner = 0;
    float weight = 1.0f;
    PoseBlend blend = PoseBlend::replace;
    PoseMask mask = PoseMask::full;
    std::int64_t ttl_ms = 0;
    const BoneOverride* bones = nullptr;
    std::size_t bone_count = 0;
};

// Immutable published view. Copies stay valid after later publishes.
class PoseSnapshot {
public:
    PoseSnapshot() noexcept = default;

    [[nodiscard]] std::uint64_t generation() const noexcept;
    [[nodiscard]] std::size_t ped_count() const noexcept;
    [[nodiscard]] bool contains_ped(std::uint64_t ped) const noexcept;

private:
    struct Core;
    friend class AnimPoseManager;
    std::shared_ptr<const Core> core_{};
};

// Publishers CAS a new shared snapshot into place. Readers copy the
// shared_ptr (acquire) and apply it with no lock. The previous snapshot
// stays alive until the last reader drops it.
class AnimPoseManager {
public:
    using Clock = std::chrono::steady_clock;

    AnimPoseManager();
    ~AnimPoseManager();

    AnimPoseManager(const AnimPoseManager&) = delete;
    AnimPoseManager& operator=(const AnimPoseManager&) = delete;

    PoseStatus set_override(const PoseOverrideDesc& desc);
    PoseStatus set_override(const PoseOverrideDesc& desc, Clock::time_point now);

    // Drops every override on this ped, any owner. Returns how many entries
    // were removed.
    std::size_t clear_ped(std::uint64_t ped);

    // Drops one bone from every override on this ped. An entry with no bones
    // left is removed. Returns how many bone rows were removed.
    std::size_t clear_bone(std::uint64_t ped, std::uint32_t bone);

    // Drops every entry with this owner tag. One linear pass over the entries.
    std::size_t clear_owner(std::uint64_t owner);

    // Drops entries whose deadline is <= now. Persistent entries stay.
    std::size_t expire(Clock::time_point now);

    [[nodiscard]] PoseSnapshot acquire() const;
    [[nodiscard]] std::uint64_t generation() const noexcept;

    // Writes rotation (xyzw), translation (xyz, w left alone), and scale
    // (xyz, w left alone) into `frame`.
    // `frame_floats` is the length of `frame`. Channel indices are masked with
    // 0x7FFF and rejected when the float4 would run past the buffer. A null
    // frame or record pointer with a non-zero count fails and writes nothing.
    // Returns false on a bad argument, an out-of-range channel, or a listed
    // bone whose index is past `count`. A bone the mask skips is not an error.
    // A zero record count does not fail a bone index. The frame is left
    // unchanged when the call returns false. Missing peds and expired entries
    // are not errors.
    bool apply_to_frame(float* frame, std::size_t frame_floats, const ChannelRecord* records,
                        std::size_t count, std::uint64_t ped, Clock::time_point now,
                        bool skip_shared_standin = false) const noexcept;

    bool apply_to_frame(float* frame, std::size_t frame_floats, const ChannelRecord* records,
                        std::size_t count, std::uint64_t ped,
                        bool skip_shared_standin = false) const noexcept;

    static PoseQuat canonicalize(PoseQuat q) noexcept;
    static PoseQuat nlerp(PoseQuat a, PoseQuat b, float t) noexcept;
    static PoseQuat slerp(PoseQuat a, PoseQuat b, float t) noexcept;

private:
    struct State;
    template <typename Edit>
    bool commit_edit(Edit&& edit);

    std::unique_ptr<State> state_;
};

// Script ped handles on 1.0.2.1 are 16 bytes. `lo` is shared across peds;
// `hi` tells them apart. A raw CPed* uses hi == 0.
struct PoseScriptHandle {
    std::uint64_t lo = 0;
    std::uint64_t hi = 0;
};

using PosePedFromHandleFn = void* (VISE_GAME_CALL*)(const std::uint64_t* handle_16b);
using PosePedSkeletonOfFn = void* (VISE_GAME_CALL*)(void* ped);
using PoseReadableFn = bool (*)(std::uintptr_t address, std::size_t size) noexcept;

struct PoseResolveFns {
    PosePedFromHandleFn ped_from_handle = nullptr;
    PosePedSkeletonOfFn ped_skeleton_of = nullptr;
    PoseReadableFn readable = nullptr;
};

struct PoseResolveResult {
    void* ped = nullptr;
    void* state = nullptr;
    std::uint32_t bone_count = 0;
};

// Passes both handle halves to ped_from_handle. When hi != 0, a null result
// stays null (lo is not a CPed*). When hi == 0, a null result may fall back
// to a readable CPed* in lo (lo >= 0x100000000 and 0x100 bytes readable).
PoseResolveResult resolve_pose_ped(std::uint64_t ped_lo, std::uint64_t ped_hi,
                                   const PoseResolveFns& fns) noexcept;

// Sum of group bone counts at state+0x14 / +0x18 / group+0x6C. 0 if the
// layout is missing or illegal. Does not invent a count from channel indices.
std::uint32_t pose_skeleton_bone_count(const void* state, PoseReadableFn readable) noexcept;

// First matching hash, or -1. A null table or a zero count is -1.
int pose_bone_index_for_hash(const std::uint32_t* hashes, std::uint32_t count,
                             std::uint32_t hash) noexcept;

// Optional name directory at state+0x1E0. Present only when the magic matches
// and the count equals the summed group bone count. Real skeletons without
// that trailer return -1.
inline constexpr std::uint32_t kPoseBoneDirectoryMagic = 0x56424F4Eu;
inline constexpr std::size_t kPoseBoneDirectoryOffset = 0x1E0u;

int pose_bone_index_from_state(const void* state, PoseReadableFn readable,
                               std::uint32_t name_hash) noexcept;

// One set_many / set_overrides_batch. Same cap AnimPoseManager uses per ped.
inline constexpr std::uint32_t kPoseBatchMaxOverrides = 4096u;

enum class PoseBatchPrep : std::uint8_t { ok = 0, invalid_argument = 1, not_found = 2 };

// Called at most once, and only after every row has passed structural checks
// (flags, finite channels, weight, ttl, and agreement on the ped-level fields).
using PoseBatchResolveFn = PoseResolveResult (*)(std::uint64_t ped_lo, std::uint64_t ped_hi, void* user);

// Read the bones already stored for this skeleton. Null bones and a zero count
// mean there is no entry yet. Not called when a row fails validation.
using PoseBatchExistingFn = void (*)(std::uint64_t state_addr, const BoneOverride** out_bones,
                                     std::size_t* out_count, void* user);

// Called once with the merged bone list. Weight, blend, and ttl_ms are the
// ped entry's single values: every input row carried the same ones.
using PoseBatchPublishFn = PoseStatus (*)(std::uint64_t state_addr, float weight, PoseBlend blend,
                                          std::int64_t ttl_ms, const BoneOverride* bones,
                                          std::size_t bone_count, void* user);

// Validates every override before resolve. `resolve` runs once. Bone indices
// are checked against that skeleton before any callback that could publish.
// A repeated bone index keeps the last row. `existing` rows stay, with updates
// replaced in place. `publish` runs once. Weight, the additive flag, and
// ttl_ms are one value for the ped; a batch whose rows disagree is
// invalid_argument and does not resolve.
[[nodiscard]] PoseBatchPrep commit_pose_override_batch(std::uint64_t ped_lo, std::uint64_t ped_hi,
                                                       const vise_anim_pose_override_v1* overrides,
                                                       std::uint32_t count, PoseBatchResolveFn resolve,
                                                       void* resolve_user, PoseBatchExistingFn existing,
                                                       void* existing_user, PoseBatchPublishFn publish,
                                                       void* publish_user);

// In-process extension of vise_anim_pose_api_v1. `base` is at offset 0 so a
// caller that only knows the public struct still sees the four public
// functions. vise.h itself is unchanged. `size` is sizeof(AnimPoseApiExt).
// bone_count and resolve_bone_name may be null on their own. The three
// handle callbacks are required together. `set_overrides_batch` is appended:
// a table is new enough when size >= sizeof(AnimPoseApiExt) and the pointer
// is set. Older tables stay usable through the handle callbacks when size
// reaches `set_overrides_batch`.
struct AnimPoseApiExt {
    vise_anim_pose_api_v1 base;
    vise_status_t(VISE_CALL* set_override_handle)(void* ctx, std::uint64_t ped_lo, std::uint64_t ped_hi,
                                                  std::uint64_t owner_tag,
                                                  const vise_anim_pose_override_v1* override);
    vise_status_t(VISE_CALL* clear_ped_handle)(void* ctx, std::uint64_t ped_lo, std::uint64_t ped_hi);
    vise_status_t(VISE_CALL* clear_bone_handle)(void* ctx, std::uint64_t ped_lo, std::uint64_t ped_hi,
                                                std::uint32_t bone);
    vise_status_t(VISE_CALL* bone_count)(void* ctx, std::uint64_t ped_lo, std::uint64_t ped_hi,
                                         std::uint32_t* out_count);
    vise_status_t(VISE_CALL* resolve_bone_name)(void* ctx, std::uint64_t ped_lo, std::uint64_t ped_hi,
                                                std::uint32_t name_hash, std::uint32_t* out_index);
    // One lock, one ped resolve, one snapshot for every bone in `overrides`.
    // Weight, additive, and ttl_ms live on the ped entry (same as
    // set_override_handle). Every row must carry the same three. A duplicate
    // bone index keeps the last row and does not append a second one.
    vise_status_t(VISE_CALL* set_overrides_batch)(void* ctx, std::uint64_t ped_lo, std::uint64_t ped_hi,
                                                  std::uint64_t owner_tag,
                                                  const vise_anim_pose_override_v1* overrides,
                                                  std::uint32_t count);
};

static_assert(offsetof(AnimPoseApiExt, base) == 0u, "public pose api stays at offset 0");
static_assert(offsetof(AnimPoseApiExt, set_overrides_batch) > offsetof(AnimPoseApiExt, resolve_bone_name),
              "batch callback is appended");
static_assert(offsetof(AnimPoseApiExt, resolve_bone_name) +
                      sizeof(decltype(AnimPoseApiExt::resolve_bone_name)) ==
                  offsetof(AnimPoseApiExt, set_overrides_batch),
              "batch callback follows resolve_bone_name with no gap");

} // namespace vise
