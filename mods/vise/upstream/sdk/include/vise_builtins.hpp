#pragma once

// Header-only C++20 wrappers for all VISE host-provided built-in natives
// (VISE::_*). Hashes and calling conventions match core/include/vise/*.hpp,
// core/src/native_{items,store,counter}.cpp, core/src/core_dll.cpp, and
// sdk/include/vise_story.hpp.

#include "vise.hpp"
#include "vise_story.hpp"

#include <cstdint>
#include <optional>

namespace vise::builtins::detail {

[[nodiscard]] inline bool push_cstr(vise::NativeCall& call, const char* text) noexcept
{
    return call.push_u64(static_cast<uint64_t>(reinterpret_cast<std::uintptr_t>(text)));
}

[[nodiscard]] inline bool push_ptr(vise::NativeCall& call, void* ptr) noexcept
{
    return call.push_u64(static_cast<uint64_t>(reinterpret_cast<std::uintptr_t>(ptr)));
}

} // namespace vise::builtins::detail

namespace vise::subtitle {

inline constexpr uint64_t show_native_hash = 0x5649534553554231ull;  // "VISESUB1"
inline constexpr uint64_t clear_native_hash = 0x5649534553554230ull; // "VISESUB0"

// duration_ms <= 0 selects the native default. Returns the subtitle handle.
[[nodiscard]] inline std::optional<uint32_t> show(vise::Host host, const char* text,
                                                  int32_t duration_ms) noexcept
{
    if (!text)
        return std::nullopt;
    vise::NativeCall call{};
    if (!call.push_u64(static_cast<uint64_t>(reinterpret_cast<uintptr_t>(text))) ||
        !call.push_i32(duration_ms)) {
        return std::nullopt;
    }
    if (host.invoke_native(show_native_hash, call) != VISE_OK || call.ctx.return_count < 1u)
        return std::nullopt;
    return call.return_u32();
}

// handle 0 clears the last handle tracked by the host.
[[nodiscard]] inline std::optional<bool> clear(vise::Host host, uint32_t handle = 0u) noexcept
{
    vise::NativeCall call{};
    if (!call.push_u32(handle))
        return std::nullopt;
    if (host.invoke_native(clear_native_hash, call) != VISE_OK || call.ctx.return_count < 1u)
        return std::nullopt;
    return call.return_bool();
}

} // namespace vise::subtitle

namespace vise::wardrobe {

inline constexpr uint64_t item_count_hash = 0x5649534557524443ull; // "VISEWRDC"
inline constexpr uint64_t get_item_hash = 0x5649534557524447ull;   // "VISEWRDG"
inline constexpr uint64_t has_item_hash = 0x5649534557524448ull;   // "VISEWRDH"
inline constexpr uint64_t add_item_hash = 0x5649534557524441ull;   // "VISEWRDA"
inline constexpr uint64_t grant_hash = 0x5649534557475254ull;      // "VISEWGRT"
inline constexpr uint64_t grant_v_hash = 0x5649534557475256ull;    // "VISEWGRV"
inline constexpr uint64_t slot_of_hash = 0x5649534557534C54ull;    // "VISEWSLT"

[[nodiscard]] inline std::optional<uint32_t> item_count(vise::Host host,
                                                       uint32_t ped_or_inv) noexcept
{
    vise::NativeCall call{};
    if (!call.push_u32(ped_or_inv))
        return std::nullopt;
    if (host.invoke_native(item_count_hash, call) != VISE_OK || call.ctx.return_count < 1u)
        return std::nullopt;
    return call.return_u32();
}

[[nodiscard]] inline std::optional<uint32_t> item_count(vise::Host host,
                                                       vise::NativeHandle ped) noexcept
{
    vise::NativeCall call{};
    if (!call.push_handle(ped))
        return std::nullopt;
    if (host.invoke_native(item_count_hash, call) != VISE_OK || call.ctx.return_count < 1u)
        return std::nullopt;
    return call.return_u32();
}

[[nodiscard]] inline std::optional<uint32_t> get_item(vise::Host host, uint32_t ped_or_inv,
                                                     uint32_t index) noexcept
{
    vise::NativeCall call{};
    if (!call.push_u32(ped_or_inv) || !call.push_u32(index))
        return std::nullopt;
    if (host.invoke_native(get_item_hash, call) != VISE_OK || call.ctx.return_count < 1u)
        return std::nullopt;
    return call.return_u32();
}

[[nodiscard]] inline std::optional<uint32_t> get_item(vise::Host host, vise::NativeHandle ped,
                                                     uint32_t index) noexcept
{
    vise::NativeCall call{};
    if (!call.push_handle(ped) || !call.push_u32(index))
        return std::nullopt;
    if (host.invoke_native(get_item_hash, call) != VISE_OK || call.ctx.return_count < 1u)
        return std::nullopt;
    return call.return_u32();
}

[[nodiscard]] inline std::optional<bool> has_item(vise::Host host, uint32_t ped_or_inv,
                                                 uint32_t item_hash) noexcept
{
    vise::NativeCall call{};
    if (!call.push_u32(ped_or_inv) || !call.push_u32(item_hash))
        return std::nullopt;
    if (host.invoke_native(has_item_hash, call) != VISE_OK || call.ctx.return_count < 1u)
        return std::nullopt;
    return call.return_bool();
}

[[nodiscard]] inline std::optional<bool> has_item(vise::Host host, vise::NativeHandle ped,
                                                 uint32_t item_hash) noexcept
{
    vise::NativeCall call{};
    if (!call.push_handle(ped) || !call.push_u32(item_hash))
        return std::nullopt;
    if (host.invoke_native(has_item_hash, call) != VISE_OK || call.ctx.return_count < 1u)
        return std::nullopt;
    return call.return_bool();
}

[[nodiscard]] inline std::optional<bool> add_item(vise::Host host, uint32_t ped_or_inv,
                                                 uint32_t item_hash,
                                                 uint32_t slot_hash = 0u) noexcept
{
    vise::NativeCall call{};
    if (!call.push_u32(ped_or_inv) || !call.push_u32(item_hash) || !call.push_u32(slot_hash))
        return std::nullopt;
    if (host.invoke_native(add_item_hash, call) != VISE_OK || call.ctx.return_count < 1u)
        return std::nullopt;
    return call.return_bool();
}

[[nodiscard]] inline std::optional<bool> add_item(vise::Host host, vise::NativeHandle ped,
                                                 uint32_t item_hash,
                                                 uint32_t slot_hash = 0u) noexcept
{
    vise::NativeCall call{};
    if (!call.push_handle(ped) || !call.push_u32(item_hash) || !call.push_u32(slot_hash))
        return std::nullopt;
    if (host.invoke_native(add_item_hash, call) != VISE_OK || call.ctx.return_count < 1u)
        return std::nullopt;
    return call.return_bool();
}

// VISE::_WARDROBE_GRANT(item_hash, slot_hash, mode) -> i32 status code.
[[nodiscard]] inline std::optional<int32_t> grant(vise::Host host, uint32_t item_hash,
                                                  uint32_t slot_hash,
                                                  uint32_t mode = 0u) noexcept
{
    vise::NativeCall call{};
    if (!call.push_u32(item_hash) || !call.push_u32(slot_hash) || !call.push_u32(mode))
        return std::nullopt;
    if (host.invoke_native(grant_hash, call) != VISE_OK || call.ctx.return_count < 1u)
        return std::nullopt;
    return call.return_i32();
}

// VISE::_WARDROBE_GRANT_V(item_hash, slot_hash, mode, variant) -> i32 status code.
[[nodiscard]] inline std::optional<int32_t> grant_v(vise::Host host, uint32_t item_hash,
                                                    uint32_t slot_hash, uint32_t mode,
                                                    uint32_t variant) noexcept
{
    vise::NativeCall call{};
    if (!call.push_u32(item_hash) || !call.push_u32(slot_hash) || !call.push_u32(mode) ||
        !call.push_u32(variant)) {
        return std::nullopt;
    }
    if (host.invoke_native(grant_v_hash, call) != VISE_OK || call.ctx.return_count < 1u)
        return std::nullopt;
    return call.return_i32();
}

// VISE::_WARDROBE_SLOT_OF(item_hash) -> u32 slot hash (0 when unknown).
[[nodiscard]] inline std::optional<uint32_t> slot_of(vise::Host host, uint32_t item_hash) noexcept
{
    vise::NativeCall call{};
    if (!call.push_u32(item_hash))
        return std::nullopt;
    if (host.invoke_native(slot_of_hash, call) != VISE_OK || call.ctx.return_count < 1u)
        return std::nullopt;
    return call.return_u32();
}

} // namespace vise::wardrobe

namespace vise::spawn {

inline constexpr uint64_t create_ped_hash = 0x5649534550454431ull;             // "VISEPED1"
inline constexpr uint64_t create_vehicle_hash = 0x5649534543525631ull;         // "VISECRV1"
inline constexpr uint64_t create_object_hash = 0x5649534543524F31ull;          // "VISECRO1"
inline constexpr uint64_t create_ped_tracked_hash = 0x5649534554525031ull;     // "VISETRP1"
inline constexpr uint64_t create_vehicle_tracked_hash = 0x5649534554525631ull; // "VISETRV1"
inline constexpr uint64_t create_object_tracked_hash = 0x5649534554524F31ull;  // "VISETRO1"
inline constexpr uint64_t create_result_hash = 0x5649534554525231ull;          // "VISETRR1"
inline constexpr uint64_t create_release_hash = 0x5649534554525831ull;         // "VISETRX1"
inline constexpr uint64_t give_item_to_ped_hash = 0x5649534547495631ull;       // "VISEGIV1"
inline constexpr uint64_t set_entity_can_break_hash = 0x5649534546524731ull;   // "VISEFRG1"

enum class TrackedState : int32_t {
    unknown = 0,
    pending = 1,
    ready = 2,
    failed = 3,
};

struct TrackedCreateResult {
    int32_t state = 0;
    vise::NativeHandle entity{};

    [[nodiscard]] constexpr TrackedState status() const noexcept
    {
        return static_cast<TrackedState>(state);
    }

    [[nodiscard]] constexpr bool ready() const noexcept
    {
        return state == static_cast<int32_t>(TrackedState::ready) && entity.valid();
    }
};

enum class ItemGiveFit : int32_t {
    keep = 0,
    swap_drop = 1,
    swap_remove = 2,
    store = 3,
};

// VISE::_CREATE_PED(model_hash, pos, heading_rad) -> 1 queued, 0 not queued.
[[nodiscard]] inline std::optional<int32_t> create_ped(vise::Host host, uint64_t model_hash,
                                                       vise::Vec3 position,
                                                       float heading_rad = 0.0f) noexcept
{
    vise::NativeCall call{};
    if (!call.push_u64(model_hash) || !call.push_vec3(position) || !call.push_f32(heading_rad))
        return std::nullopt;
    if (host.invoke_native(create_ped_hash, call) != VISE_OK || call.ctx.return_count < 1u)
        return std::nullopt;
    return call.return_i32();
}

// VISE::_CREATE_VEHICLE(model_hash, pos, heading_rad) -> 1 queued, 0 busy, -1 refused.
[[nodiscard]] inline std::optional<int32_t> create_vehicle(vise::Host host, uint64_t model_hash,
                                                           vise::Vec3 position,
                                                           float heading_rad = 0.0f) noexcept
{
    vise::NativeCall call{};
    if (!call.push_u64(model_hash) || !call.push_vec3(position) || !call.push_f32(heading_rad))
        return std::nullopt;
    if (host.invoke_native(create_vehicle_hash, call) != VISE_OK || call.ctx.return_count < 1u)
        return std::nullopt;
    return call.return_i32();
}

// VISE::_CREATE_OBJECT(model_hash, pos, dynamic) -> 1 queued, 0 not queued.
[[nodiscard]] inline std::optional<int32_t> create_object(vise::Host host, uint64_t model_hash,
                                                          vise::Vec3 position,
                                                          bool dynamic = true) noexcept
{
    vise::NativeCall call{};
    if (!call.push_u64(model_hash) || !call.push_vec3(position) || !call.push_bool(dynamic))
        return std::nullopt;
    if (host.invoke_native(create_object_hash, call) != VISE_OK || call.ctx.return_count < 1u)
        return std::nullopt;
    return call.return_i32();
}

// VISE::_CREATE_PED_TRACKED(model_hash, pos, heading_rad) -> u32 request id (0 = refused).
[[nodiscard]] inline std::optional<uint32_t> create_ped_tracked(vise::Host host,
                                                                uint64_t model_hash,
                                                                vise::Vec3 position,
                                                                float heading_rad = 0.0f) noexcept
{
    vise::NativeCall call{};
    if (!call.push_u64(model_hash) || !call.push_vec3(position) || !call.push_f32(heading_rad))
        return std::nullopt;
    if (host.invoke_native(create_ped_tracked_hash, call) != VISE_OK || call.ctx.return_count < 1u)
        return std::nullopt;
    return call.return_u32();
}

// VISE::_CREATE_VEHICLE_TRACKED(model_hash, pos, heading_rad) -> u32 request id (0 = refused).
[[nodiscard]] inline std::optional<uint32_t>
create_vehicle_tracked(vise::Host host, uint64_t model_hash, vise::Vec3 position,
                       float heading_rad = 0.0f) noexcept
{
    vise::NativeCall call{};
    if (!call.push_u64(model_hash) || !call.push_vec3(position) || !call.push_f32(heading_rad))
        return std::nullopt;
    if (host.invoke_native(create_vehicle_tracked_hash, call) != VISE_OK ||
        call.ctx.return_count < 1u) {
        return std::nullopt;
    }
    return call.return_u32();
}

// VISE::_CREATE_OBJECT_TRACKED(model_hash, pos, dynamic) -> u32 request id (0 = refused).
[[nodiscard]] inline std::optional<uint32_t> create_object_tracked(vise::Host host,
                                                                   uint64_t model_hash,
                                                                   vise::Vec3 position,
                                                                   bool dynamic = true) noexcept
{
    vise::NativeCall call{};
    if (!call.push_u64(model_hash) || !call.push_vec3(position) || !call.push_bool(dynamic))
        return std::nullopt;
    if (host.invoke_native(create_object_tracked_hash, call) != VISE_OK ||
        call.ctx.return_count < 1u) {
        return std::nullopt;
    }
    return call.return_u32();
}

// VISE::_CREATE_RESULT(request_id) -> { state, 16-byte entity handle }.
[[nodiscard]] inline std::optional<TrackedCreateResult>
create_result(vise::Host host, uint32_t request_id) noexcept
{
    vise::NativeCall call{};
    if (!call.push_u32(request_id))
        return std::nullopt;
    if (host.invoke_native(create_result_hash, call) != VISE_OK || call.ctx.return_count < 3u)
        return std::nullopt;
    return TrackedCreateResult{call.return_i32(0u), call.return_handle(1u)};
}

// VISE::_CREATE_RELEASE(request_id) -> true if request id was released.
[[nodiscard]] inline std::optional<bool> create_release(vise::Host host,
                                                        uint32_t request_id) noexcept
{
    vise::NativeCall call{};
    if (!call.push_u32(request_id))
        return std::nullopt;
    if (host.invoke_native(create_release_hash, call) != VISE_OK || call.ctx.return_count < 1u)
        return std::nullopt;
    return call.return_bool();
}

// VISE::_GIVE_ITEM_TO_PED(ped, item_hash, count, fit) -> true if game took the request.
[[nodiscard]] inline std::optional<bool>
give_item_to_ped(vise::Host host, vise::NativeHandle ped, uint32_t item_hash, int32_t count = 1,
                 int32_t fit = static_cast<int32_t>(ItemGiveFit::swap_remove)) noexcept
{
    vise::NativeCall call{};
    if (!call.push_handle(ped) || !call.push_u32(item_hash) || !call.push_i32(count) ||
        !call.push_i32(fit)) {
        return std::nullopt;
    }
    if (host.invoke_native(give_item_to_ped_hash, call) != VISE_OK || call.ctx.return_count < 1u)
        return std::nullopt;
    return call.return_bool();
}

[[nodiscard]] inline std::optional<bool> give_item_to_ped(vise::Host host, vise::NativeHandle ped,
                                                          uint32_t item_hash, int32_t count,
                                                          ItemGiveFit fit) noexcept
{
    return give_item_to_ped(host, ped, item_hash, count, static_cast<int32_t>(fit));
}

// VISE::_SET_ENTITY_CAN_BREAK(entity, can_break) -> number of fragment instances updated.
[[nodiscard]] inline std::optional<int32_t>
set_entity_can_break(vise::Host host, vise::NativeHandle entity, bool can_break) noexcept
{
    vise::NativeCall call{};
    if (!call.push_handle(entity) || !call.push_bool(can_break))
        return std::nullopt;
    if (host.invoke_native(set_entity_can_break_hash, call) != VISE_OK ||
        call.ctx.return_count < 1u) {
        return std::nullopt;
    }
    return call.return_i32();
}

} // namespace vise::spawn

namespace vise::vehicle {

inline constexpr uint64_t get_part_param_f32_hash = 0x5649534556504746ull;  // "VISEVPGF"
inline constexpr uint64_t set_part_param_f32_hash = 0x5649534556505346ull;  // "VISEVPSF"
inline constexpr uint64_t get_part_param_i32_hash = 0x5649534556504749ull;  // "VISEVPGI"
inline constexpr uint64_t set_part_param_i32_hash = 0x5649534556505349ull;  // "VISEVPSI"
inline constexpr uint64_t get_part_param_bool_hash = 0x5649534556504742ull; // "VISEVPGB"
inline constexpr uint64_t set_part_param_bool_hash = 0x5649534556505342ull; // "VISEVPSB"
inline constexpr uint64_t reset_part_param_hash = 0x5649534556505254ull;    // "VISEVPRT"
inline constexpr uint64_t get_part_count_hash = 0x5649534556505043ull;      // "VISEVPPC"
inline constexpr uint64_t get_part_id_at_hash = 0x5649534556505049ull;      // "VISEVPPI"
inline constexpr uint64_t get_param_count_hash = 0x5649534556504D43ull;     // "VISEVPMC"
inline constexpr uint64_t get_param_at_hash = 0x5649534556504D49ull;        // "VISEVPMI"

inline constexpr uint64_t get_handling_f32_hash = 0x5649534556484746ull;          // "VISEVHGF"
inline constexpr uint64_t set_handling_f32_hash = 0x5649534556485346ull;          // "VISEVHSF"
inline constexpr uint64_t reset_handling_field_hash = 0x5649534556485246ull;      // "VISEVHRF"
inline constexpr uint64_t reset_handling_hash = 0x5649534556485241ull;            // "VISEVHRA"
inline constexpr uint64_t get_handling_field_count_hash = 0x5649534556484643ull;  // "VISEVHFC"
inline constexpr uint64_t get_handling_field_at_hash = 0x5649534556484641ull;     // "VISEVHFA"
inline constexpr uint64_t get_handling_field_name_at_hash = 0x564953455648464Eull;// "VISEVHFN"
inline constexpr uint64_t get_mod_kit_hash_hash = 0x56495345564D4B48ull;          // "VISEVMKH"
inline constexpr uint64_t get_mod_kit_group_count_hash = 0x56495345564D4743ull;   // "VISEVMGC"
inline constexpr uint64_t get_mod_kit_item_count_hash = 0x56495345564D4943ull;    // "VISEVMIC"
inline constexpr uint64_t get_mod_kit_item_hash_hash = 0x56495345564D4948ull;     // "VISEVMIH"

inline constexpr uint64_t set_plate_text_hash = 0x5649534556504C53ull;            // "VISEVPLS"
inline constexpr uint64_t get_plate_text_hash = 0x5649534556504C47ull;            // "VISEVPLG"
inline constexpr uint64_t get_paint_count_hash = 0x5649534556504E43ull;           // "VISEVPNC"
inline constexpr uint64_t get_paint_info_at_hash = 0x5649534556504E41ull;         // "VISEVPNA"
inline constexpr uint64_t get_paint_rgb_hash = 0x5649534556504E52ull;             // "VISEVPNR"
inline constexpr uint64_t get_preset_count_hash = 0x5649534556505243ull;          // "VISEVPRC"
inline constexpr uint64_t get_preset_at_hash = 0x5649534556505241ull;             // "VISEVPRA"
inline constexpr uint64_t get_light_group_count_hash = 0x56495345564C4743ull;     // "VISEVLGC"
inline constexpr uint64_t get_light_group_at_hash = 0x56495345564C4741ull;        // "VISEVLGA"
inline constexpr uint64_t add_kit_hash = 0x56495345564B4144ull;                   // "VISEVKAD"

enum class PartParamTag : int32_t {
    unknown = 0,
    boolean = 1,
    f32 = 2,
    u32 = 3,
    i32 = 4,
};

struct VehicleParamInfo {
    uint32_t param_hash = 0u;
    PartParamTag tag = PartParamTag::unknown;
};

struct PaintInfo {
    uint32_t hash = 0u;
    uint32_t rgba = 0u;
};

// VISE::_GET_VEHICLE_PART_PARAM_F32(vehicle, part_id, param_id) -> float value (nullopt if absent).
[[nodiscard]] inline std::optional<float> get_part_param_f32(vise::Host host,
                                                             vise::NativeHandle vehicle,
                                                             uint32_t part_id,
                                                             uint32_t param_id) noexcept
{
    vise::NativeCall call{};
    if (!call.push_handle(vehicle) || !call.push_u32(part_id) || !call.push_u32(param_id))
        return std::nullopt;
    if (host.invoke_native(get_part_param_f32_hash, call) != VISE_OK ||
        call.ctx.return_count < 2u || !call.return_bool(0u)) {
        return std::nullopt;
    }
    return call.return_f32(1u);
}

// VISE::_SET_VEHICLE_PART_PARAM_F32(vehicle, part_id, param_id, value) -> bool.
[[nodiscard]] inline std::optional<bool> set_part_param_f32(vise::Host host,
                                                            vise::NativeHandle vehicle,
                                                            uint32_t part_id, uint32_t param_id,
                                                            float value) noexcept
{
    vise::NativeCall call{};
    if (!call.push_handle(vehicle) || !call.push_u32(part_id) || !call.push_u32(param_id) ||
        !call.push_f32(value)) {
        return std::nullopt;
    }
    if (host.invoke_native(set_part_param_f32_hash, call) != VISE_OK || call.ctx.return_count < 1u)
        return std::nullopt;
    return call.return_bool();
}

// VISE::_GET_VEHICLE_PART_PARAM_I32(vehicle, part_id, param_id) -> int32_t (nullopt if absent).
[[nodiscard]] inline std::optional<int32_t> get_part_param_i32(vise::Host host,
                                                               vise::NativeHandle vehicle,
                                                               uint32_t part_id,
                                                               uint32_t param_id) noexcept
{
    vise::NativeCall call{};
    if (!call.push_handle(vehicle) || !call.push_u32(part_id) || !call.push_u32(param_id))
        return std::nullopt;
    if (host.invoke_native(get_part_param_i32_hash, call) != VISE_OK ||
        call.ctx.return_count < 2u || !call.return_bool(0u)) {
        return std::nullopt;
    }
    return call.return_i32(1u);
}

// VISE::_SET_VEHICLE_PART_PARAM_I32(vehicle, part_id, param_id, value) -> bool.
[[nodiscard]] inline std::optional<bool> set_part_param_i32(vise::Host host,
                                                            vise::NativeHandle vehicle,
                                                            uint32_t part_id, uint32_t param_id,
                                                            int32_t value) noexcept
{
    vise::NativeCall call{};
    if (!call.push_handle(vehicle) || !call.push_u32(part_id) || !call.push_u32(param_id) ||
        !call.push_i32(value)) {
        return std::nullopt;
    }
    if (host.invoke_native(set_part_param_i32_hash, call) != VISE_OK || call.ctx.return_count < 1u)
        return std::nullopt;
    return call.return_bool();
}

// VISE::_GET_VEHICLE_PART_PARAM_BOOL(vehicle, part_id, param_id) -> bool (nullopt if absent).
[[nodiscard]] inline std::optional<bool> get_part_param_bool(vise::Host host,
                                                             vise::NativeHandle vehicle,
                                                             uint32_t part_id,
                                                             uint32_t param_id) noexcept
{
    vise::NativeCall call{};
    if (!call.push_handle(vehicle) || !call.push_u32(part_id) || !call.push_u32(param_id))
        return std::nullopt;
    if (host.invoke_native(get_part_param_bool_hash, call) != VISE_OK ||
        call.ctx.return_count < 2u || !call.return_bool(0u)) {
        return std::nullopt;
    }
    return call.return_bool(1u);
}

// VISE::_SET_VEHICLE_PART_PARAM_BOOL(vehicle, part_id, param_id, value) -> bool.
[[nodiscard]] inline std::optional<bool> set_part_param_bool(vise::Host host,
                                                             vise::NativeHandle vehicle,
                                                             uint32_t part_id, uint32_t param_id,
                                                             bool value) noexcept
{
    vise::NativeCall call{};
    if (!call.push_handle(vehicle) || !call.push_u32(part_id) || !call.push_u32(param_id) ||
        !call.push_bool(value)) {
        return std::nullopt;
    }
    if (host.invoke_native(set_part_param_bool_hash, call) != VISE_OK ||
        call.ctx.return_count < 1u) {
        return std::nullopt;
    }
    return call.return_bool();
}

// VISE::_RESET_VEHICLE_PART_PARAM(vehicle, part_id, param_id) -> bool.
[[nodiscard]] inline std::optional<bool> reset_part_param(vise::Host host,
                                                          vise::NativeHandle vehicle,
                                                          uint32_t part_id,
                                                          uint32_t param_id) noexcept
{
    vise::NativeCall call{};
    if (!call.push_handle(vehicle) || !call.push_u32(part_id) || !call.push_u32(param_id))
        return std::nullopt;
    if (host.invoke_native(reset_part_param_hash, call) != VISE_OK || call.ctx.return_count < 1u)
        return std::nullopt;
    return call.return_bool();
}

// VISE::_GET_VEHICLE_PART_COUNT(vehicle) -> part count, or -1 on error.
[[nodiscard]] inline std::optional<int32_t> get_part_count(vise::Host host,
                                                           vise::NativeHandle vehicle) noexcept
{
    vise::NativeCall call{};
    if (!call.push_handle(vehicle))
        return std::nullopt;
    if (host.invoke_native(get_part_count_hash, call) != VISE_OK || call.ctx.return_count < 1u)
        return std::nullopt;
    return call.return_i32();
}

// VISE::_GET_VEHICLE_PART_ID_AT(vehicle, index) -> u32 part hash (0 on invalid index).
[[nodiscard]] inline std::optional<uint32_t>
get_part_id_at(vise::Host host, vise::NativeHandle vehicle, int32_t index) noexcept
{
    vise::NativeCall call{};
    if (!call.push_handle(vehicle) || !call.push_i32(index))
        return std::nullopt;
    if (host.invoke_native(get_part_id_at_hash, call) != VISE_OK || call.ctx.return_count < 1u)
        return std::nullopt;
    return call.return_u32();
}

// VISE::_GET_VEHICLE_PARAM_COUNT() -> parameter count, or -1 on error.
[[nodiscard]] inline std::optional<int32_t> get_param_count(vise::Host host) noexcept
{
    vise::NativeCall call{};
    if (host.invoke_native(get_param_count_hash, call) != VISE_OK || call.ctx.return_count < 1u)
        return std::nullopt;
    return call.return_i32();
}

// VISE::_GET_VEHICLE_PARAM_AT(index) -> { param_hash, tag }.
[[nodiscard]] inline std::optional<VehicleParamInfo> get_param_at(vise::Host host,
                                                                  int32_t index) noexcept
{
    vise::NativeCall call{};
    if (!call.push_i32(index))
        return std::nullopt;
    if (host.invoke_native(get_param_at_hash, call) != VISE_OK || call.ctx.return_count < 2u)
        return std::nullopt;
    return VehicleParamInfo{call.return_u32(0u), static_cast<PartParamTag>(call.return_i32(1u))};
}

// VISE::_GET_VEHICLE_HANDLING_F32(vehicle, field_hash) -> float (nullopt if absent/invalid).
[[nodiscard]] inline std::optional<float> get_handling_f32(vise::Host host,
                                                           vise::NativeHandle vehicle,
                                                           uint32_t field_hash) noexcept
{
    vise::NativeCall call{};
    if (!call.push_handle(vehicle) || !call.push_u32(field_hash))
        return std::nullopt;
    if (host.invoke_native(get_handling_f32_hash, call) != VISE_OK || call.ctx.return_count < 2u ||
        !call.return_bool(0u)) {
        return std::nullopt;
    }
    return call.return_f32(1u);
}

// VISE::_SET_VEHICLE_HANDLING_F32(vehicle, field_hash, value) -> bool.
[[nodiscard]] inline std::optional<bool> set_handling_f32(vise::Host host,
                                                          vise::NativeHandle vehicle,
                                                          uint32_t field_hash,
                                                          float value) noexcept
{
    vise::NativeCall call{};
    if (!call.push_handle(vehicle) || !call.push_u32(field_hash) || !call.push_f32(value))
        return std::nullopt;
    if (host.invoke_native(set_handling_f32_hash, call) != VISE_OK || call.ctx.return_count < 1u)
        return std::nullopt;
    return call.return_bool();
}

// VISE::_RESET_VEHICLE_HANDLING_FIELD(vehicle, field_hash) -> bool.
[[nodiscard]] inline std::optional<bool> reset_handling_field(vise::Host host,
                                                              vise::NativeHandle vehicle,
                                                              uint32_t field_hash) noexcept
{
    vise::NativeCall call{};
    if (!call.push_handle(vehicle) || !call.push_u32(field_hash))
        return std::nullopt;
    if (host.invoke_native(reset_handling_field_hash, call) != VISE_OK ||
        call.ctx.return_count < 1u) {
        return std::nullopt;
    }
    return call.return_bool();
}

// VISE::_RESET_VEHICLE_HANDLING(vehicle) -> bool.
[[nodiscard]] inline std::optional<bool> reset_handling(vise::Host host,
                                                        vise::NativeHandle vehicle) noexcept
{
    vise::NativeCall call{};
    if (!call.push_handle(vehicle))
        return std::nullopt;
    if (host.invoke_native(reset_handling_hash, call) != VISE_OK || call.ctx.return_count < 1u)
        return std::nullopt;
    return call.return_bool();
}

// VISE::_GET_VEHICLE_HANDLING_FIELD_COUNT() -> field count, or -1 on error.
[[nodiscard]] inline std::optional<int32_t> get_handling_field_count(vise::Host host) noexcept
{
    vise::NativeCall call{};
    if (host.invoke_native(get_handling_field_count_hash, call) != VISE_OK ||
        call.ctx.return_count < 1u) {
        return std::nullopt;
    }
    return call.return_i32();
}

// VISE::_GET_VEHICLE_HANDLING_FIELD_AT(index) -> canonical u32 JOAAT32 hash (0 on invalid index).
[[nodiscard]] inline std::optional<uint32_t> get_handling_field_at(vise::Host host,
                                                                   int32_t index) noexcept
{
    vise::NativeCall call{};
    if (!call.push_i32(index))
        return std::nullopt;
    if (host.invoke_native(get_handling_field_at_hash, call) != VISE_OK ||
        call.ctx.return_count < 1u) {
        return std::nullopt;
    }
    return call.return_u32();
}

// VISE::_GET_VEHICLE_HANDLING_FIELD_NAME_AT(index, out_buf, out_size) -> bytes written (excluding NUL).
[[nodiscard]] inline std::optional<int32_t> get_handling_field_name_at(vise::Host host,
                                                                       int32_t index, char* out_buf,
                                                                       int32_t out_size) noexcept
{
    if (!out_buf || out_size < 1)
        return std::nullopt;
    vise::NativeCall call{};
    if (!call.push_i32(index) || !vise::builtins::detail::push_ptr(call, out_buf) ||
        !call.push_i32(out_size)) {
        return std::nullopt;
    }
    if (host.invoke_native(get_handling_field_name_at_hash, call) != VISE_OK ||
        call.ctx.return_count < 1u) {
        return std::nullopt;
    }
    return call.return_i32();
}

// VISE::_GET_VEHICLE_MOD_KIT_HASH(vehicle) -> u32 fitted mod kit hash (0 if none).
[[nodiscard]] inline std::optional<uint32_t> get_mod_kit_hash(vise::Host host,
                                                              vise::NativeHandle vehicle) noexcept
{
    vise::NativeCall call{};
    if (!call.push_handle(vehicle))
        return std::nullopt;
    if (host.invoke_native(get_mod_kit_hash_hash, call) != VISE_OK || call.ctx.return_count < 1u)
        return std::nullopt;
    return call.return_u32();
}

// VISE::_GET_VEHICLE_MOD_KIT_GROUP_COUNT(kit_hash) -> group count (0 if unknown).
[[nodiscard]] inline std::optional<int32_t> get_mod_kit_group_count(vise::Host host,
                                                                    uint32_t kit_hash) noexcept
{
    vise::NativeCall call{};
    if (!call.push_u32(kit_hash))
        return std::nullopt;
    if (host.invoke_native(get_mod_kit_group_count_hash, call) != VISE_OK ||
        call.ctx.return_count < 1u) {
        return std::nullopt;
    }
    return call.return_i32();
}

// VISE::_GET_VEHICLE_MOD_KIT_ITEM_COUNT(kit_hash, group_index) -> item count (0 if out of range).
[[nodiscard]] inline std::optional<int32_t>
get_mod_kit_item_count(vise::Host host, uint32_t kit_hash, int32_t group_index) noexcept
{
    vise::NativeCall call{};
    if (!call.push_u32(kit_hash) || !call.push_i32(group_index))
        return std::nullopt;
    if (host.invoke_native(get_mod_kit_item_count_hash, call) != VISE_OK ||
        call.ctx.return_count < 1u) {
        return std::nullopt;
    }
    return call.return_i32();
}

// VISE::_GET_VEHICLE_MOD_KIT_ITEM_HASH(kit_hash, group_index, item_index) -> u32 item hash.
[[nodiscard]] inline std::optional<uint32_t> get_mod_kit_item_hash(vise::Host host,
                                                                   uint32_t kit_hash,
                                                                   int32_t group_index,
                                                                   int32_t item_index) noexcept
{
    vise::NativeCall call{};
    if (!call.push_u32(kit_hash) || !call.push_i32(group_index) || !call.push_i32(item_index))
        return std::nullopt;
    if (host.invoke_native(get_mod_kit_item_hash_hash, call) != VISE_OK ||
        call.ctx.return_count < 1u) {
        return std::nullopt;
    }
    return call.return_u32();
}

// VISE::_SET_VEHICLE_PLATE_TEXT(vehicle, text) -> bool (1..8 printable ASCII chars).
[[nodiscard]] inline std::optional<bool> set_plate_text(vise::Host host,
                                                        vise::NativeHandle vehicle,
                                                        const char* text) noexcept
{
    if (!text)
        return std::nullopt;
    vise::NativeCall call{};
    if (!call.push_handle(vehicle) || !vise::builtins::detail::push_cstr(call, text))
        return std::nullopt;
    if (host.invoke_native(set_plate_text_hash, call) != VISE_OK || call.ctx.return_count < 1u)
        return std::nullopt;
    return call.return_bool();
}

// VISE::_GET_VEHICLE_PLATE_TEXT(vehicle, out_buf, out_size) -> bytes written (excluding NUL).
[[nodiscard]] inline std::optional<int32_t> get_plate_text(vise::Host host,
                                                           vise::NativeHandle vehicle,
                                                           char* out_buf,
                                                           int32_t out_size) noexcept
{
    if (!out_buf || out_size < 1)
        return std::nullopt;
    vise::NativeCall call{};
    if (!call.push_handle(vehicle) || !vise::builtins::detail::push_ptr(call, out_buf) ||
        !call.push_i32(out_size)) {
        return std::nullopt;
    }
    if (host.invoke_native(get_plate_text_hash, call) != VISE_OK || call.ctx.return_count < 1u)
        return std::nullopt;
    return call.return_i32();
}

// VISE::_GET_PAINT_COUNT() -> valid g_PaintCatalog entry count (0 if unavailable).
[[nodiscard]] inline std::optional<int32_t> get_paint_count(vise::Host host) noexcept
{
    vise::NativeCall call{};
    if (host.invoke_native(get_paint_count_hash, call) != VISE_OK || call.ctx.return_count < 1u)
        return std::nullopt;
    return call.return_i32();
}

// VISE::_GET_PAINT_INFO_AT(index) -> { paint_hash, packed_rgba }.
[[nodiscard]] inline std::optional<PaintInfo> get_paint_info_at(vise::Host host,
                                                                int32_t index) noexcept
{
    vise::NativeCall call{};
    if (!call.push_i32(index))
        return std::nullopt;
    if (host.invoke_native(get_paint_info_at_hash, call) != VISE_OK || call.ctx.return_count < 2u)
        return std::nullopt;
    return PaintInfo{call.return_u32(0u), call.return_u32(1u)};
}

// VISE::_GET_PAINT_RGB(paint_hash) -> packed RGBA u32 (nullopt if not found).
[[nodiscard]] inline std::optional<uint32_t> get_paint_rgb(vise::Host host,
                                                           uint32_t paint_hash) noexcept
{
    vise::NativeCall call{};
    if (!call.push_u32(paint_hash))
        return std::nullopt;
    if (host.invoke_native(get_paint_rgb_hash, call) != VISE_OK || call.ctx.return_count < 2u ||
        !call.return_bool(0u)) {
        return std::nullopt;
    }
    return call.return_u32(1u);
}

// VISE::_GET_VEHICLE_PRESET_COUNT() -> valid g_VehiclePresetCatalog entry count.
[[nodiscard]] inline std::optional<int32_t> get_preset_count(vise::Host host) noexcept
{
    vise::NativeCall call{};
    if (host.invoke_native(get_preset_count_hash, call) != VISE_OK || call.ctx.return_count < 1u)
        return std::nullopt;
    return call.return_i32();
}

// VISE::_GET_VEHICLE_PRESET_AT(index) -> u32 preset hash (0 if out of range).
[[nodiscard]] inline std::optional<uint32_t> get_preset_at(vise::Host host, int32_t index) noexcept
{
    vise::NativeCall call{};
    if (!call.push_i32(index))
        return std::nullopt;
    if (host.invoke_native(get_preset_at_hash, call) != VISE_OK || call.ctx.return_count < 1u)
        return std::nullopt;
    return call.return_u32();
}

// VISE::_GET_VEHICLE_LIGHT_GROUP_COUNT() -> g_LightGroupHashesByBitIdx count (0..64).
[[nodiscard]] inline std::optional<int32_t> get_light_group_count(vise::Host host) noexcept
{
    vise::NativeCall call{};
    if (host.invoke_native(get_light_group_count_hash, call) != VISE_OK ||
        call.ctx.return_count < 1u) {
        return std::nullopt;
    }
    return call.return_i32();
}

// VISE::_GET_VEHICLE_LIGHT_GROUP_AT(bit_index) -> u32 light-group hash (0 if out of range).
[[nodiscard]] inline std::optional<uint32_t> get_light_group_at(vise::Host host,
                                                                int32_t bit_index) noexcept
{
    vise::NativeCall call{};
    if (!call.push_i32(bit_index))
        return std::nullopt;
    if (host.invoke_native(get_light_group_at_hash, call) != VISE_OK || call.ctx.return_count < 1u)
        return std::nullopt;
    return call.return_u32();
}

// VISE::_VEHICLE_KIT_ADD(kit_hash, model, shop_types, shop_count, name, description, parts,
// part_count) -> i32 (1 on sale, <0 refused). description may be null.
[[nodiscard]] inline std::optional<int32_t>
add_kit(vise::Host host, uint32_t kit_hash, const char* model, const uint32_t* shop_types,
        uint32_t shop_count, const char* name, const char* description, const uint32_t* parts,
        uint32_t part_count) noexcept
{
    if (!model || !shop_types || !name || !parts)
        return std::nullopt;
    vise::NativeCall call{};
    if (!call.push_u32(kit_hash) || !vise::builtins::detail::push_cstr(call, model) ||
        !vise::builtins::detail::push_ptr(call, const_cast<uint32_t*>(shop_types)) ||
        !call.push_u32(shop_count) || !vise::builtins::detail::push_cstr(call, name) ||
        !vise::builtins::detail::push_cstr(call, description) ||
        !vise::builtins::detail::push_ptr(call, const_cast<uint32_t*>(parts)) ||
        !call.push_u32(part_count)) {
        return std::nullopt;
    }
    if (host.invoke_native(add_kit_hash, call) != VISE_OK || call.ctx.return_count < 1u)
        return std::nullopt;
    return call.return_i32();
}

} // namespace vise::vehicle

namespace vise::ui {

inline constexpr uint64_t show_hint_hash = 0x56495345484E5431ull;                   // "VISEHNT1"
inline constexpr uint64_t set_interaction_prompt_text_hash = 0x5649534549505431ull; // "VISEIPT1"
inline constexpr uint64_t show_objective_hash = 0x564953454F424A31ull;              // "VISEOBJ1"
inline constexpr uint64_t clear_objective_hash = 0x564953454F424A30ull;             // "VISEOBJ0"
inline constexpr uint64_t add_text_message_hash = 0x5649534554584D31ull;            // "VISETXM1"

// VISE::_SHOW_HINT(title, body, seconds, f34, f38, f3c, f40) -> message id (0 on refusal).
// title may be nullptr or "" for no title line; body must be non-null.
[[nodiscard]] inline std::optional<int32_t>
show_hint(vise::Host host, const char* title, const char* body, float seconds = 0.0f,
          uint32_t field_34 = 0u, uint32_t field_38 = 0u, uint32_t field_3c = 0u,
          uint32_t field_40 = 0u) noexcept
{
    if (!body)
        return std::nullopt;
    const char* safe_title = title ? title : "";
    vise::NativeCall call{};
    if (!vise::builtins::detail::push_cstr(call, safe_title) ||
        !vise::builtins::detail::push_cstr(call, body) || !call.push_f32(seconds) ||
        !call.push_u32(field_34) || !call.push_u32(field_38) || !call.push_u32(field_3c) ||
        !call.push_u32(field_40)) {
        return std::nullopt;
    }
    if (host.invoke_native(show_hint_hash, call) != VISE_OK || call.ctx.return_count < 1u)
        return std::nullopt;
    return call.return_i32();
}

// VISE::_SET_INTERACTION_PROMPT_TEXT(interaction_id, text) -> void. Returns true on VISE_OK.
[[nodiscard]] inline bool set_interaction_prompt_text(vise::Host host, int32_t interaction_id,
                                                      const char* text) noexcept
{
    if (!text)
        return false;
    vise::NativeCall call{};
    if (!call.push_i32(interaction_id) || !vise::builtins::detail::push_cstr(call, text))
        return false;
    return host.invoke_native(set_interaction_prompt_text_hash, call) == VISE_OK;
}

// VISE::_SHOW_OBJECTIVE(text, duration_ms) -> u32 objective id (0 on refusal).
[[nodiscard]] inline std::optional<uint32_t> show_objective(vise::Host host, const char* text,
                                                            int32_t duration_ms = 0) noexcept
{
    if (!text)
        return std::nullopt;
    vise::NativeCall call{};
    if (!vise::builtins::detail::push_cstr(call, text) || !call.push_i32(duration_ms))
        return std::nullopt;
    if (host.invoke_native(show_objective_hash, call) != VISE_OK || call.ctx.return_count < 1u)
        return std::nullopt;
    return call.return_u32();
}

// VISE::_CLEAR_OBJECTIVE(id) -> bool.
[[nodiscard]] inline std::optional<bool> clear_objective(vise::Host host, uint32_t id) noexcept
{
    vise::NativeCall call{};
    if (!call.push_u32(id))
        return std::nullopt;
    if (host.invoke_native(clear_objective_hash, call) != VISE_OK || call.ctx.return_count < 1u)
        return std::nullopt;
    return call.return_bool();
}

// VISE::_ADD_TEXT_MESSAGE(message_hash) -> bool.
[[nodiscard]] inline std::optional<bool> add_text_message(vise::Host host,
                                                          uint32_t message_hash) noexcept
{
    vise::NativeCall call{};
    if (!call.push_u32(message_hash))
        return std::nullopt;
    if (host.invoke_native(add_text_message_hash, call) != VISE_OK || call.ctx.return_count < 1u)
        return std::nullopt;
    return call.return_bool();
}

} // namespace vise::ui

namespace vise::text {

inline constexpr uint64_t set_label_hash = 0x5649534554584C31ull;   // "VISETXL1"
inline constexpr uint64_t clear_label_hash = 0x5649534554584C30ull; // "VISETXL0"
inline constexpr uint64_t get_label_hash = 0x5649534554584C47ull;   // "VISETXLG"
inline constexpr uint64_t set_hash = 0x5649534554585354ull;         // "VISETXST"

// VISE::_SET_TEXT_LABEL(label_hash, words) -> bool.
[[nodiscard]] inline std::optional<bool> set_label(vise::Host host, uint32_t label_hash,
                                                   const char* words) noexcept
{
    if (!words)
        return std::nullopt;
    vise::NativeCall call{};
    if (!call.push_u32(label_hash) || !vise::builtins::detail::push_cstr(call, words))
        return std::nullopt;
    if (host.invoke_native(set_label_hash, call) != VISE_OK || call.ctx.return_count < 1u)
        return std::nullopt;
    return call.return_bool();
}

// VISE::_CLEAR_TEXT_LABEL(label_hash) -> bool.
[[nodiscard]] inline std::optional<bool> clear_label(vise::Host host,
                                                     uint32_t label_hash) noexcept
{
    vise::NativeCall call{};
    if (!call.push_u32(label_hash))
        return std::nullopt;
    if (host.invoke_native(clear_label_hash, call) != VISE_OK || call.ctx.return_count < 1u)
        return std::nullopt;
    return call.return_bool();
}

// VISE::_GET_TEXT_LABEL(label_hash, out_buf, buf_size) -> byte length written without NUL (0 if absent).
[[nodiscard]] inline std::optional<int32_t> get_label(vise::Host host, uint32_t label_hash,
                                                      char* out_buf, int32_t buf_size) noexcept
{
    if (!out_buf || buf_size < 1)
        return std::nullopt;
    vise::NativeCall call{};
    if (!call.push_u32(label_hash) || !vise::builtins::detail::push_ptr(call, out_buf) ||
        !call.push_i32(buf_size)) {
        return std::nullopt;
    }
    if (host.invoke_native(get_label_hash, call) != VISE_OK || call.ctx.return_count < 1u)
        return std::nullopt;
    return call.return_i32();
}

// VISE::_TEXT_SET(text_hash, words) -> bool.
[[nodiscard]] inline std::optional<bool> set(vise::Host host, uint32_t text_hash,
                                             const char* words) noexcept
{
    if (!words)
        return std::nullopt;
    vise::NativeCall call{};
    if (!call.push_u32(text_hash) || !vise::builtins::detail::push_cstr(call, words))
        return std::nullopt;
    if (host.invoke_native(set_hash, call) != VISE_OK || call.ctx.return_count < 1u)
        return std::nullopt;
    return call.return_bool();
}

} // namespace vise::text

namespace vise::timecycle {

inline constexpr uint64_t set_var_override_hash = 0x5649534554435631ull;   // "VISETCV1"
inline constexpr uint64_t clear_var_override_hash = 0x5649534554435630ull; // "VISETCV0"
inline constexpr uint64_t get_var_hash = 0x5649534554435647ull;            // "VISETCVG"

// VISE::_SET_TIMECYCLE_VAR_OVERRIDE(var_hash, value) -> bool.
[[nodiscard]] inline std::optional<bool> set_var_override(vise::Host host, uint32_t var_hash,
                                                          float value) noexcept
{
    vise::NativeCall call{};
    if (!call.push_u32(var_hash) || !call.push_f32(value))
        return std::nullopt;
    if (host.invoke_native(set_var_override_hash, call) != VISE_OK || call.ctx.return_count < 1u)
        return std::nullopt;
    return call.return_bool();
}

// VISE::_CLEAR_TIMECYCLE_VAR_OVERRIDE(var_hash) -> bool.
[[nodiscard]] inline std::optional<bool> clear_var_override(vise::Host host,
                                                            uint32_t var_hash) noexcept
{
    vise::NativeCall call{};
    if (!call.push_u32(var_hash))
        return std::nullopt;
    if (host.invoke_native(clear_var_override_hash, call) != VISE_OK ||
        call.ctx.return_count < 1u) {
        return std::nullopt;
    }
    return call.return_bool();
}

// VISE::_GET_TIMECYCLE_VAR(var_hash) -> float value (NaN when variable does not exist).
[[nodiscard]] inline std::optional<float> get_var(vise::Host host, uint32_t var_hash) noexcept
{
    vise::NativeCall call{};
    if (!call.push_u32(var_hash))
        return std::nullopt;
    if (host.invoke_native(get_var_hash, call) != VISE_OK || call.ctx.return_count < 1u)
        return std::nullopt;
    return call.return_f32();
}

} // namespace vise::timecycle

namespace vise::gps {

inline constexpr uint64_t start_route_hash = 0x5649534547505331ull;         // "VISEGPS1"
inline constexpr uint64_t start_route_to_blip_hash = 0x5649534547505332ull; // "VISEGPS2"

// VISE::_START_GPS_ROUTE(slot, colour, flags, target_pos, target_entity) -> true if dispatched.
[[nodiscard]] inline std::optional<bool>
start_route(vise::Host host, int32_t slot, uint32_t colour, uint32_t flags, vise::Vec3 target_pos,
            vise::NativeHandle target_entity = {}) noexcept
{
    vise::NativeCall call{};
    if (!call.push_i32(slot) || !call.push_u32(colour) || !call.push_u32(flags) ||
        !call.push_vec3(target_pos) || !call.push_handle(target_entity)) {
        return std::nullopt;
    }
    if (host.invoke_native(start_route_hash, call) != VISE_OK || call.ctx.return_count < 1u)
        return std::nullopt;
    return call.return_bool();
}

// VISE::_START_GPS_ROUTE_TO_BLIP(slot, colour, flags, blip) -> true if dispatched.
[[nodiscard]] inline std::optional<bool> start_route_to_blip(vise::Host host, int32_t slot,
                                                             uint32_t colour, uint32_t flags,
                                                             int32_t blip) noexcept
{
    vise::NativeCall call{};
    if (!call.push_i32(slot) || !call.push_u32(colour) || !call.push_u32(flags) ||
        !call.push_i32(blip)) {
        return std::nullopt;
    }
    if (host.invoke_native(start_route_to_blip_hash, call) != VISE_OK ||
        call.ctx.return_count < 1u) {
        return std::nullopt;
    }
    return call.return_bool();
}

} // namespace vise::gps

namespace vise::economy {

inline constexpr uint64_t add_cash_hash = 0x5649534543415331ull;         // "VISECAS1"
inline constexpr uint64_t get_bank_balance_hash = 0x5649534542414E4Bull; // "VISEBANK"
inline constexpr uint64_t lx_bank_hash = 0x4C5842414E4B3031ull;          // "LXBANK01"
inline constexpr uint64_t bank_credit_hash = 0x56495345424B4352ull;      // "VISEBKCR"
inline constexpr uint64_t bank_room_hash = 0x56495345424B524Dull;        // "VISEBKRM"
inline constexpr uint64_t bank_debit_hash = 0x56495345424B4442ull;       // "VISEBKDB"

inline constexpr uint32_t pathset_wallet = 0x96F2DE61u;
inline constexpr uint32_t pathset_bank = 0x545AA73Au;
inline constexpr uint32_t pathset_stash = 0xA1768710u;

// VISE::_ADD_CASH(pathset, delta) -> new balance (or -1 when unavailable).
[[nodiscard]] inline std::optional<int64_t> add_cash(vise::Host host, uint32_t pathset,
                                                     int64_t delta) noexcept
{
    vise::NativeCall call{};
    if (!call.push_u32(pathset) || !call.push_i64(delta))
        return std::nullopt;
    if (host.invoke_native(add_cash_hash, call) != VISE_OK || call.ctx.return_count < 1u)
        return std::nullopt;
    return call.return_i64();
}

// VISE::_GET_BANK_BALANCE(sync_hud) -> combined bank balance (or -1).
[[nodiscard]] inline std::optional<int64_t> get_bank_balance(vise::Host host,
                                                             bool sync_hud = false) noexcept
{
    vise::NativeCall call{};
    if (!call.push_u32(sync_hud ? 1u : 0u))
        return std::nullopt;
    if (host.invoke_native(get_bank_balance_hash, call) != VISE_OK || call.ctx.return_count < 1u)
        return std::nullopt;
    return call.return_i64();
}

// VISE::_LX_BANK(sync_hud) -> combined bank balance alias (or -1).
[[nodiscard]] inline std::optional<int64_t> lx_bank(vise::Host host,
                                                    bool sync_hud = false) noexcept
{
    vise::NativeCall call{};
    if (!call.push_u32(sync_hud ? 1u : 0u))
        return std::nullopt;
    if (host.invoke_native(lx_bank_hash, call) != VISE_OK || call.ctx.return_count < 1u)
        return std::nullopt;
    return call.return_i64();
}

// VISE::_BANK_CREDIT(amount) -> credited amount (0 when full, -1 on error).
[[nodiscard]] inline std::optional<int64_t> bank_credit(vise::Host host, int64_t amount) noexcept
{
    vise::NativeCall call{};
    if (!call.push_i64(amount))
        return std::nullopt;
    if (host.invoke_native(bank_credit_hash, call) != VISE_OK || call.ctx.return_count < 1u)
        return std::nullopt;
    return call.return_i64();
}

// VISE::_BANK_ROOM() -> remaining BuckMe bank room (0 when full, -1 on error).
[[nodiscard]] inline std::optional<int64_t> bank_room(vise::Host host) noexcept
{
    vise::NativeCall call{};
    if (host.invoke_native(bank_room_hash, call) != VISE_OK || call.ctx.return_count < 1u)
        return std::nullopt;
    return call.return_i64();
}

// VISE::_BANK_DEBIT(amount) -> debited amount (0 when insufficient, -1 on error/busy).
[[nodiscard]] inline std::optional<int64_t> bank_debit(vise::Host host, int64_t amount) noexcept
{
    vise::NativeCall call{};
    if (!call.push_i64(amount))
        return std::nullopt;
    if (host.invoke_native(bank_debit_hash, call) != VISE_OK || call.ctx.return_count < 1u)
        return std::nullopt;
    return call.return_i64();
}

} // namespace vise::economy

// Note: vise::story (9 natives: _FLOW_RUN, _FLOW_STATUS, _FLOW_IS_RUNNING,
// _FLOW_ACTIVE_COUNT, _FLOW_ACTIVE_NODE, _FLOW_REFRESH, _FLOW_PASS_NODE,
// _IS_MISSION_ACTIVE, _STORY_SAVE_WRITE_COUNT) is provided via "vise_story.hpp".

namespace vise::items {

inline constexpr uint64_t info_find_hash = 0x564953454954464Eull;                  // "VISEITFN"
inline constexpr uint64_t info_count_hash = 0x5649534549544354ull;                 // "VISEITCT"
inline constexpr uint64_t info_hash_at_hash = 0x5649534549544841ull;               // "VISEITHA"
inline constexpr uint64_t info_add_hash = 0x5649534549494144ull;                   // "VISEIIAD"
inline constexpr uint64_t info_preload_hash = 0x5649534549505245ull;               // "VISEIPRE"
inline constexpr uint64_t own_kit_hash = 0x56495345494B4954ull;                    // "VISEIKIT"
inline constexpr uint64_t set_add_like_hash = 0x564953455341444Cull;               // "VISESADL"
inline constexpr uint64_t set_add_section_hash = 0x5649534553414453ull;            // "VISESADS"
inline constexpr uint64_t set_name_hash = 0x56495345494E414Dull;                   // "VISEINAM"
inline constexpr uint64_t set_add_to_node_hash = 0x564953455341544Eull;            // "VISESATN"
inline constexpr uint64_t cost_set_hash = 0x5649534549435354ull;                   // "VISEICST"
inline constexpr uint64_t cost_clear_hash = 0x564953454943434Cull;                 // "VISEICCL"
inline constexpr uint64_t load_outfit_collection_hash = 0x564953454F434C31ull;     // "VISEOCL1"
inline constexpr uint64_t request_model_outfit_hash = 0x564953454D4F5231ull;       // "VISEMOR1"
inline constexpr uint64_t get_outfit_collection_item_hash = 0x564953454F434931ull; // "VISEOCI1"

// VISE::_ITEM_INFO_FIND(item_hash) -> u64 CItemInfo address (0 when unknown).
[[nodiscard]] inline std::optional<uint64_t> info_find(vise::Host host,
                                                       uint32_t item_hash) noexcept
{
    vise::NativeCall call{};
    if (!call.push_u32(item_hash))
        return std::nullopt;
    if (host.invoke_native(info_find_hash, call) != VISE_OK || call.ctx.return_count < 1u)
        return std::nullopt;
    return call.return_u64();
}

// VISE::_ITEM_INFO_COUNT() -> u32 number of item infos.
[[nodiscard]] inline std::optional<uint32_t> info_count(vise::Host host) noexcept
{
    vise::NativeCall call{};
    if (host.invoke_native(info_count_hash, call) != VISE_OK || call.ctx.return_count < 1u)
        return std::nullopt;
    return call.return_u32();
}

// VISE::_ITEM_INFO_HASH_AT(index) -> u32 item hash at sorted index.
[[nodiscard]] inline std::optional<uint32_t> info_hash_at(vise::Host host, uint32_t index) noexcept
{
    vise::NativeCall call{};
    if (!call.push_u32(index))
        return std::nullopt;
    if (host.invoke_native(info_hash_at_hash, call) != VISE_OK || call.ctx.return_count < 1u)
        return std::nullopt;
    return call.return_u32();
}

// VISE::_ITEM_INFO_ADD(item_hash, template_hash) -> true if registered or already known.
[[nodiscard]] inline std::optional<bool> info_add(vise::Host host, uint32_t item_hash,
                                                  uint32_t template_hash) noexcept
{
    vise::NativeCall call{};
    if (!call.push_u32(item_hash) || !call.push_u32(template_hash))
        return std::nullopt;
    if (host.invoke_native(info_add_hash, call) != VISE_OK || call.ctx.return_count < 1u)
        return std::nullopt;
    return call.return_bool();
}

// VISE::_ITEM_INFO_PRELOAD(item_hash, template_hash) -> i32 (1 listed/unlisted, 0 failed, -1 not ready).
[[nodiscard]] inline std::optional<int32_t> info_preload(vise::Host host, uint32_t item_hash,
                                                         uint32_t template_hash) noexcept
{
    vise::NativeCall call{};
    if (!call.push_u32(item_hash) || !call.push_u32(template_hash))
        return std::nullopt;
    if (host.invoke_native(info_preload_hash, call) != VISE_OK || call.ctx.return_count < 1u)
        return std::nullopt;
    return call.return_i32();
}

// VISE::_ITEM_OWN_KIT(item_hash) -> i32 (1 done, 0 unknown item, -1 not ready).
[[nodiscard]] inline std::optional<int32_t> own_kit(vise::Host host, uint32_t item_hash) noexcept
{
    vise::NativeCall call{};
    if (!call.push_u32(item_hash))
        return std::nullopt;
    if (host.invoke_native(own_kit_hash, call) != VISE_OK || call.ctx.return_count < 1u)
        return std::nullopt;
    return call.return_i32();
}

// VISE::_ITEM_SET_ADD_LIKE(item_hash, template_hash) -> nodes modified (<0 on error).
[[nodiscard]] inline std::optional<int32_t> set_add_like(vise::Host host, uint32_t item_hash,
                                                         uint32_t template_hash) noexcept
{
    vise::NativeCall call{};
    if (!call.push_u32(item_hash) || !call.push_u32(template_hash))
        return std::nullopt;
    if (host.invoke_native(set_add_like_hash, call) != VISE_OK || call.ctx.return_count < 1u)
        return std::nullopt;
    return call.return_i32();
}

// VISE::_ITEM_SET_ADD_SECTION(parent_key, new_key, template_key, item_hash) -> sections added (<0 on error).
[[nodiscard]] inline std::optional<int32_t> set_add_section(vise::Host host, uint32_t parent_key,
                                                            uint32_t new_key, uint32_t template_key,
                                                            uint32_t item_hash) noexcept
{
    vise::NativeCall call{};
    if (!call.push_u32(parent_key) || !call.push_u32(new_key) || !call.push_u32(template_key) ||
        !call.push_u32(item_hash)) {
        return std::nullopt;
    }
    if (host.invoke_native(set_add_section_hash, call) != VISE_OK || call.ctx.return_count < 1u)
        return std::nullopt;
    return call.return_i32();
}

// VISE::_ITEM_SET_NAME(item_hash, name) -> i32 (1 done, <0 on error).
[[nodiscard]] inline std::optional<int32_t> set_name(vise::Host host, uint32_t item_hash,
                                                     const char* name) noexcept
{
    if (!name)
        return std::nullopt;
    vise::NativeCall call{};
    if (!call.push_u32(item_hash) || !vise::builtins::detail::push_cstr(call, name))
        return std::nullopt;
    if (host.invoke_native(set_name_hash, call) != VISE_OK || call.ctx.return_count < 1u)
        return std::nullopt;
    return call.return_i32();
}

// VISE::_ITEM_SET_ADD_TO_NODE(node_key, item_hash) -> nodes modified (<0 on error).
[[nodiscard]] inline std::optional<int32_t> set_add_to_node(vise::Host host, uint32_t node_key,
                                                            uint32_t item_hash) noexcept
{
    vise::NativeCall call{};
    if (!call.push_u32(node_key) || !call.push_u32(item_hash))
        return std::nullopt;
    if (host.invoke_native(set_add_to_node_hash, call) != VISE_OK || call.ctx.return_count < 1u)
        return std::nullopt;
    return call.return_i32();
}

// VISE::_ITEM_COST_SET(item_hash, price, template_hash) -> i32 status code.
[[nodiscard]] inline std::optional<int32_t> cost_set(vise::Host host, uint32_t item_hash,
                                                     uint32_t price,
                                                     uint32_t template_hash = 0u) noexcept
{
    vise::NativeCall call{};
    if (!call.push_u32(item_hash) || !call.push_u32(price) || !call.push_u32(template_hash))
        return std::nullopt;
    if (host.invoke_native(cost_set_hash, call) != VISE_OK || call.ctx.return_count < 1u)
        return std::nullopt;
    return call.return_i32();
}

// VISE::_ITEM_COST_CLEAR(item_hash) -> i32 (1 cleared, 0 not set, <0 on error).
[[nodiscard]] inline std::optional<int32_t> cost_clear(vise::Host host,
                                                       uint32_t item_hash) noexcept
{
    vise::NativeCall call{};
    if (!call.push_u32(item_hash))
        return std::nullopt;
    if (host.invoke_native(cost_clear_hash, call) != VISE_OK || call.ctx.return_count < 1u)
        return std::nullopt;
    return call.return_i32();
}

// VISE::_LOAD_OUTFIT_COLLECTION(collection) -> bool.
[[nodiscard]] inline std::optional<bool> load_outfit_collection(vise::Host host,
                                                                int32_t collection) noexcept
{
    vise::NativeCall call{};
    if (!call.push_i32(collection))
        return std::nullopt;
    if (host.invoke_native(load_outfit_collection_hash, call) != VISE_OK ||
        call.ctx.return_count < 1u) {
        return std::nullopt;
    }
    return call.return_bool();
}

// VISE::_REQUEST_MODEL_OUTFIT(model_hash, outfit_hash) -> 16-byte outfit request handle.
[[nodiscard]] inline std::optional<vise::NativeHandle>
request_model_outfit(vise::Host host, uint64_t model_hash, uint32_t outfit_hash) noexcept
{
    vise::NativeCall call{};
    if (!call.push_u64(model_hash) || !call.push_u32(outfit_hash))
        return std::nullopt;
    if (host.invoke_native(request_model_outfit_hash, call) != VISE_OK ||
        call.ctx.return_count < 2u) {
        return std::nullopt;
    }
    return call.return_handle(0u);
}

// VISE::_GET_OUTFIT_COLLECTION_ITEM(collection, index) -> packed (variant << 32 | item_hash), 0 past end.
[[nodiscard]] inline std::optional<uint64_t>
get_outfit_collection_item(vise::Host host, int32_t collection, int32_t index) noexcept
{
    vise::NativeCall call{};
    if (!call.push_i32(collection) || !call.push_i32(index))
        return std::nullopt;
    if (host.invoke_native(get_outfit_collection_item_hash, call) != VISE_OK ||
        call.ctx.return_count < 1u) {
        return std::nullopt;
    }
    return call.return_u64();
}

} // namespace vise::items

namespace vise::store {

inline constexpr uint64_t item_add_hash = 0x5649534553544941ull;     // "VISESTIA"
inline constexpr uint64_t item_info_hash = 0x5649534553544946ull;    // "VISESTIF"
inline constexpr uint64_t open_section_hash = 0x564953454F50534Eull; // "VISEOPSN"
inline constexpr uint64_t kit_loaded_hash = 0x56495345534B4954ull;   // "VISESKIT"
inline constexpr uint64_t item_show_hash = 0x5649534553545348ull;    // "VISESTSH"
inline constexpr uint64_t racks_watch_hash = 0x56495345524B5754ull;  // "VISERKWT"
inline constexpr uint64_t counter_open_hash = 0x56495345434E5452ull; // "VISECNTR"

// VISE::_STORE_ITEM_ADD(item_hash, price, template_hash) -> i32 status code.
[[nodiscard]] inline std::optional<int32_t> item_add(vise::Host host, uint32_t item_hash,
                                                     uint32_t price,
                                                     uint32_t template_hash = 0u) noexcept
{
    vise::NativeCall call{};
    if (!call.push_u32(item_hash) || !call.push_u32(price) || !call.push_u32(template_hash))
        return std::nullopt;
    if (host.invoke_native(item_add_hash, call) != VISE_OK || call.ctx.return_count < 1u)
        return std::nullopt;
    return call.return_i32();
}

// VISE::_STORE_ITEM_INFO(item_hash) -> hit count (or -1 if unknown/not ready).
[[nodiscard]] inline std::optional<int32_t> item_info(vise::Host host, uint32_t item_hash) noexcept
{
    vise::NativeCall call{};
    if (!call.push_u32(item_hash))
        return std::nullopt;
    if (host.invoke_native(item_info_hash, call) != VISE_OK || call.ctx.return_count < 1u)
        return std::nullopt;
    return call.return_i32();
}

// VISE::_STORE_OPEN_SECTION(section_key, seconds) -> rack lists redirected (0 off, <0 error).
[[nodiscard]] inline std::optional<int32_t> open_section(vise::Host host, uint32_t section_key,
                                                         uint64_t seconds) noexcept
{
    vise::NativeCall call{};
    if (!call.push_u32(section_key) || !call.push_u64(seconds))
        return std::nullopt;
    if (host.invoke_native(open_section_hash, call) != VISE_OK || call.ctx.return_count < 1u)
        return std::nullopt;
    return call.return_i32();
}

// VISE::_STORE_KIT_LOADED(item_hash) -> 1 loaded, 0 not loaded, -1 unknown.
[[nodiscard]] inline std::optional<int32_t> kit_loaded(vise::Host host,
                                                       uint32_t item_hash) noexcept
{
    vise::NativeCall call{};
    if (!call.push_u32(item_hash))
        return std::nullopt;
    if (host.invoke_native(kit_loaded_hash, call) != VISE_OK || call.ctx.return_count < 1u)
        return std::nullopt;
    return call.return_i32();
}

// VISE::_STORE_ITEM_SHOW(item_hash, visible) -> 1 updated, 0 unknown, -1 not ready.
[[nodiscard]] inline std::optional<int32_t> item_show(vise::Host host, uint32_t item_hash,
                                                      bool visible) noexcept
{
    vise::NativeCall call{};
    if (!call.push_u32(item_hash) || !call.push_u32(visible ? 1u : 0u))
        return std::nullopt;
    if (host.invoke_native(item_show_hash, call) != VISE_OK || call.ctx.return_count < 1u)
        return std::nullopt;
    return call.return_i32();
}

// VISE::_STORE_RACKS_WATCH() -> live rack count (or -1 when unavailable).
[[nodiscard]] inline std::optional<int32_t> racks_watch(vise::Host host) noexcept
{
    vise::NativeCall call{};
    if (host.invoke_native(racks_watch_hash, call) != VISE_OK || call.ctx.return_count < 1u)
        return std::nullopt;
    return call.return_i32();
}

// VISE::_STORE_COUNTER_OPEN(x, y, z, reach[, wanted_category]) -> 1 opened, 0 none in reach, <0 error.
[[nodiscard]] inline std::optional<int32_t> counter_open(vise::Host host, vise::Vec3 position,
                                                         float reach = 0.0f,
                                                         uint32_t wanted_category = 0u) noexcept
{
    vise::NativeCall call{};
    if (!call.push_f32(position.x) || !call.push_f32(position.y) || !call.push_f32(position.z) ||
        !call.push_f32(reach)) {
        return std::nullopt;
    }
    if (wanted_category != 0u && !call.push_u32(wanted_category))
        return std::nullopt;
    if (host.invoke_native(counter_open_hash, call) != VISE_OK || call.ctx.return_count < 1u)
        return std::nullopt;
    return call.return_i32();
}

} // namespace vise::store

namespace vise::phone {

inline constexpr uint64_t notify_hash = 0x5649534550484E31ull;           // "VISEPHN1"
inline constexpr uint64_t play_sound_hash = 0x5649534550485331ull;       // "VISEPHS1"
inline constexpr uint64_t incoming_call_hash = 0x5649534550484331ull;    // "VISEPHC1"
inline constexpr uint64_t call_state_hash = 0x5649534550484332ull;       // "VISEPHC2"
inline constexpr uint64_t end_call_hash = 0x5649534550484330ull;         // "VISEPHC0"
inline constexpr uint64_t sms_send_hash = 0x56495345534D5331ull;         // "VISESMS1"
inline constexpr uint64_t sms_set_replies_hash = 0x56495345534D5332ull;  // "VISESMS2"
inline constexpr uint64_t sms_poll_reply_hash = 0x56495345534D5333ull;   // "VISESMS3"
inline constexpr uint64_t sms_clear_thread_hash = 0x56495345534D5330ull; // "VISESMS0"

inline constexpr uint32_t notify_sms = 0x1u;
inline constexpr uint32_t notify_call = 0x2u;
inline constexpr uint32_t notify_silent = 0x4u;
inline constexpr uint32_t notify_label = 0x8u;

inline constexpr uint32_t call_idle = 0u;
inline constexpr uint32_t call_ringing = 1u;
inline constexpr uint32_t call_active = 2u;
inline constexpr uint32_t call_ended = 3u;

inline constexpr int32_t call_action_poll = 0;
inline constexpr int32_t call_action_answer = 1;

inline constexpr uint32_t end_hangup = 0u;
inline constexpr uint32_t end_decline = 1u;
inline constexpr uint32_t end_dismiss = 2u;

inline constexpr int32_t sms_incoming = 0;
inline constexpr int32_t sms_outgoing = 1;

inline constexpr uint32_t sound_notification = 0x175D347Au;
inline constexpr uint32_t sound_ring = 0xE078DA14u;
inline constexpr uint32_t sound_hangup = 0xC45824E7u;

struct CallStateResult {
    uint32_t phase = call_idle;
    uint32_t call_id = 0u;
    uint32_t contact = 0u;
};

struct SmsPollResult {
    int32_t reply = -1;
    uint32_t unread = 0u;
};

// VISE::_PHONE_NOTIFY(contact, sender, title, body, flags) -> u32 notice id.
[[nodiscard]] inline std::optional<uint32_t> notify(vise::Host host, uint32_t contact,
                                                    const char* sender, const char* title,
                                                    const char* body,
                                                    uint32_t flags = 0u) noexcept
{
    if (!body)
        return std::nullopt;
    const char* safe_sender = sender ? sender : "";
    const char* safe_title = title ? title : "";
    vise::NativeCall call{};
    if (!call.push_u32(contact) || !vise::builtins::detail::push_cstr(call, safe_sender) ||
        !vise::builtins::detail::push_cstr(call, safe_title) ||
        !vise::builtins::detail::push_cstr(call, body) || !call.push_u32(flags)) {
        return std::nullopt;
    }
    if (host.invoke_native(notify_hash, call) != VISE_OK || call.ctx.return_count < 1u)
        return std::nullopt;
    return call.return_u32();
}

// Timed form: VISE::_PHONE_NOTIFY(contact, sender, title, body, flags, picture, duration_ms) -> u32 display id.
[[nodiscard]] inline std::optional<uint32_t> notify(vise::Host host, uint32_t contact,
                                                    const char* sender, const char* title,
                                                    const char* body, uint32_t flags,
                                                    uint64_t picture,
                                                    uint32_t duration_ms) noexcept
{
    if (!body)
        return std::nullopt;
    const char* safe_sender = sender ? sender : "";
    const char* safe_title = title ? title : "";
    vise::NativeCall call{};
    if (!call.push_u32(contact) || !vise::builtins::detail::push_cstr(call, safe_sender) ||
        !vise::builtins::detail::push_cstr(call, safe_title) ||
        !vise::builtins::detail::push_cstr(call, body) || !call.push_u32(flags) ||
        !call.push_u64(picture) || !call.push_u32(duration_ms)) {
        return std::nullopt;
    }
    if (host.invoke_native(notify_hash, call) != VISE_OK || call.ctx.return_count < 1u)
        return std::nullopt;
    return call.return_u32();
}

// VISE::_PHONE_PLAY_SOUND(cue) -> bool.
[[nodiscard]] inline std::optional<bool> play_sound(vise::Host host, uint32_t cue) noexcept
{
    vise::NativeCall call{};
    if (!call.push_u32(cue))
        return std::nullopt;
    if (host.invoke_native(play_sound_hash, call) != VISE_OK || call.ctx.return_count < 1u)
        return std::nullopt;
    return call.return_bool();
}

// VISE::_PHONE_INCOMING_CALL(contact, caller, status, flags) -> u32 call id.
[[nodiscard]] inline std::optional<uint32_t> incoming_call(vise::Host host, uint32_t contact,
                                                           const char* caller,
                                                           const char* status = "",
                                                           uint32_t flags = 0u) noexcept
{
    if (!caller)
        return std::nullopt;
    const char* safe_status = status ? status : "";
    vise::NativeCall call{};
    if (!call.push_u32(contact) || !vise::builtins::detail::push_cstr(call, caller) ||
        !vise::builtins::detail::push_cstr(call, safe_status) || !call.push_u32(flags)) {
        return std::nullopt;
    }
    if (host.invoke_native(incoming_call_hash, call) != VISE_OK || call.ctx.return_count < 1u)
        return std::nullopt;
    return call.return_u32();
}

// VISE::_PHONE_CALL_STATE(action) -> { phase, call_id, contact }.
[[nodiscard]] inline std::optional<CallStateResult>
call_state(vise::Host host, int32_t action = call_action_poll) noexcept
{
    vise::NativeCall call{};
    if (!call.push_i32(action))
        return std::nullopt;
    if (host.invoke_native(call_state_hash, call) != VISE_OK || call.ctx.return_count < 3u)
        return std::nullopt;
    return CallStateResult{call.return_u32(0u), call.return_u32(1u), call.return_u32(2u)};
}

// VISE::_PHONE_END_CALL(reason) -> bool.
[[nodiscard]] inline std::optional<bool> end_call(vise::Host host,
                                                  uint32_t reason = end_hangup) noexcept
{
    vise::NativeCall call{};
    if (!call.push_u32(reason))
        return std::nullopt;
    if (host.invoke_native(end_call_hash, call) != VISE_OK || call.ctx.return_count < 1u)
        return std::nullopt;
    return call.return_bool();
}

// VISE::_SMS_SEND(contact, body, direction, stock_hash) -> u32 message id.
[[nodiscard]] inline std::optional<uint32_t> sms_send(vise::Host host, uint32_t contact,
                                                      const char* body,
                                                      int32_t direction = sms_incoming,
                                                      uint32_t stock_hash = 0u) noexcept
{
    if (!body)
        return std::nullopt;
    vise::NativeCall call{};
    if (!call.push_u32(contact) || !vise::builtins::detail::push_cstr(call, body) ||
        !call.push_i32(direction) || !call.push_u32(stock_hash)) {
        return std::nullopt;
    }
    if (host.invoke_native(sms_send_hash, call) != VISE_OK || call.ctx.return_count < 1u)
        return std::nullopt;
    return call.return_u32();
}

// VISE::_SMS_SET_REPLIES(contact, replies) -> reply count (or -1 on error).
[[nodiscard]] inline std::optional<int32_t> sms_set_replies(vise::Host host, uint32_t contact,
                                                            const char* replies) noexcept
{
    if (!replies)
        return std::nullopt;
    vise::NativeCall call{};
    if (!call.push_u32(contact) || !vise::builtins::detail::push_cstr(call, replies))
        return std::nullopt;
    if (host.invoke_native(sms_set_replies_hash, call) != VISE_OK || call.ctx.return_count < 1u)
        return std::nullopt;
    return call.return_i32();
}

// VISE::_SMS_POLL_REPLY(contact, choice) -> { reply, unread }.
[[nodiscard]] inline std::optional<SmsPollResult> sms_poll_reply(vise::Host host, uint32_t contact,
                                                                 int32_t choice = -1) noexcept
{
    vise::NativeCall call{};
    if (!call.push_u32(contact) || !call.push_i32(choice))
        return std::nullopt;
    if (host.invoke_native(sms_poll_reply_hash, call) != VISE_OK || call.ctx.return_count < 2u)
        return std::nullopt;
    return SmsPollResult{call.return_i32(0u), call.return_u32(1u)};
}

// VISE::_SMS_CLEAR_THREAD(contact) -> bool.
[[nodiscard]] inline std::optional<bool> sms_clear_thread(vise::Host host,
                                                          uint32_t contact) noexcept
{
    vise::NativeCall call{};
    if (!call.push_u32(contact))
        return std::nullopt;
    if (host.invoke_native(sms_clear_thread_hash, call) != VISE_OK || call.ctx.return_count < 1u)
        return std::nullopt;
    return call.return_bool();
}

} // namespace vise::phone

namespace vise::social {

inline constexpr uint64_t register_profile_hash = 0x56495345534F4331ull; // "VISESOC1"
inline constexpr uint64_t add_post_hash = 0x56495345534F4332ull;         // "VISESOC2"
inline constexpr uint64_t add_comment_hash = 0x56495345534F4333ull;      // "VISESOC3"
inline constexpr uint64_t set_like_hash = 0x56495345534F4334ull;         // "VISESOC4"
inline constexpr uint64_t poll_event_hash = 0x56495345534F4335ull;       // "VISESOC5"
inline constexpr uint64_t clear_hash = 0x56495345534F4336ull;            // "VISESOC6"
inline constexpr uint64_t snapshot_hash = 0x56495345534F4337ull;         // "VISESOC7"
inline constexpr uint64_t remove_hash = 0x56495345534F4338ull;           // "VISESOC8"
inline constexpr uint64_t set_image_hash = 0x56495345534F4339ull;        // "VISESOC9"
inline constexpr uint64_t set_interact_hash = 0x56495345534F4341ull;     // "VISESOCA"

enum class RecordKind : uint32_t {
    profile = 1u,
    post = 2u,
    comment = 3u,
};

enum class EventKind : uint32_t {
    none = 0u,
    profile_added = 1u,
    profile_removed = 2u,
    post_added = 3u,
    post_removed = 4u,
    comment_added = 5u,
    post_liked = 6u,
    comment_liked = 7u,
    interacted = 8u,
    cleared = 9u,
};

inline constexpr uint32_t profile_verified = 1u;
inline constexpr uint32_t profile_persist = 2u;

inline constexpr uint32_t post_liked_by_player = 1u;
inline constexpr uint32_t post_comments_closed = 2u;
inline constexpr uint32_t post_persist = 4u;

inline constexpr uint32_t comment_player_author = 2u;
inline constexpr uint32_t comment_persist = 4u;

struct SocialEventResult {
    uint32_t kind = 0u;
    uint32_t primary_id = 0u;
    uint32_t secondary_id = 0u;

    [[nodiscard]] constexpr EventKind event_kind() const noexcept
    {
        return static_cast<EventKind>(kind);
    }
};

// VISE::_SOCIAL_REGISTER_PROFILE(...) -> u32 profile id (0 on refusal).
[[nodiscard]] inline std::optional<uint32_t>
register_profile(vise::Host host, const char* handle, const char* display_name,
                 const char* bio = "", uint64_t avatar_key = 0u, uint32_t followers = 0u,
                 uint32_t following = 0u, uint32_t contact_id = 0u, uint32_t contact_hash = 0u,
                 uint32_t flags = 0u) noexcept
{
    if (!handle || !display_name)
        return std::nullopt;
    const char* safe_bio = bio ? bio : "";
    vise::NativeCall call{};
    if (!vise::builtins::detail::push_cstr(call, handle) ||
        !vise::builtins::detail::push_cstr(call, display_name) ||
        !vise::builtins::detail::push_cstr(call, safe_bio) || !call.push_u64(avatar_key) ||
        !call.push_u32(followers) || !call.push_u32(following) || !call.push_u32(contact_id) ||
        !call.push_u32(contact_hash) || !call.push_u32(flags)) {
        return std::nullopt;
    }
    if (host.invoke_native(register_profile_hash, call) != VISE_OK || call.ctx.return_count < 1u)
        return std::nullopt;
    return call.return_u32();
}

// VISE::_SOCIAL_ADD_POST(...) -> u32 post id (0 on refusal).
[[nodiscard]] inline std::optional<uint32_t>
add_post(vise::Host host, uint32_t profile_id, uint64_t image_key, const char* caption,
         const char* location = "", const char* timestamp = "", uint32_t likes = 0u,
         uint32_t flags = 0u, const char* key = "") noexcept
{
    if (!caption)
        return std::nullopt;
    const char* safe_location = location ? location : "";
    const char* safe_timestamp = timestamp ? timestamp : "";
    const char* safe_key = key ? key : "";
    vise::NativeCall call{};
    if (!call.push_u32(profile_id) || !call.push_u64(image_key) ||
        !vise::builtins::detail::push_cstr(call, caption) ||
        !vise::builtins::detail::push_cstr(call, safe_location) ||
        !vise::builtins::detail::push_cstr(call, safe_timestamp) || !call.push_u32(likes) ||
        !call.push_u32(flags) || !vise::builtins::detail::push_cstr(call, safe_key)) {
        return std::nullopt;
    }
    if (host.invoke_native(add_post_hash, call) != VISE_OK || call.ctx.return_count < 1u)
        return std::nullopt;
    return call.return_u32();
}

// VISE::_SOCIAL_ADD_COMMENT(...) -> u32 comment id (0 on refusal).
[[nodiscard]] inline std::optional<uint32_t>
add_comment(vise::Host host, uint32_t post_id, uint32_t author_profile_id,
            const char* author_handle, const char* body, const char* timestamp = "",
            uint32_t flags = 0u) noexcept
{
    if (!author_handle || !body)
        return std::nullopt;
    const char* safe_timestamp = timestamp ? timestamp : "";
    vise::NativeCall call{};
    if (!call.push_u32(post_id) || !call.push_u32(author_profile_id) ||
        !vise::builtins::detail::push_cstr(call, author_handle) ||
        !vise::builtins::detail::push_cstr(call, body) ||
        !vise::builtins::detail::push_cstr(call, safe_timestamp) || !call.push_u32(flags)) {
        return std::nullopt;
    }
    if (host.invoke_native(add_comment_hash, call) != VISE_OK || call.ctx.return_count < 1u)
        return std::nullopt;
    return call.return_u32();
}

// VISE::_SOCIAL_SET_LIKE(kind, id, liked) -> new like count (or -1 on error).
[[nodiscard]] inline std::optional<int32_t> set_like(vise::Host host, uint32_t kind, uint32_t id,
                                                     bool liked) noexcept
{
    vise::NativeCall call{};
    if (!call.push_u32(kind) || !call.push_u32(id) || !call.push_bool(liked))
        return std::nullopt;
    if (host.invoke_native(set_like_hash, call) != VISE_OK || call.ctx.return_count < 1u)
        return std::nullopt;
    return call.return_i32();
}

[[nodiscard]] inline std::optional<int32_t> set_like(vise::Host host, RecordKind kind, uint32_t id,
                                                     bool liked) noexcept
{
    return set_like(host, static_cast<uint32_t>(kind), id, liked);
}

// VISE::_SOCIAL_POLL_EVENT() -> { kind, primary_id, secondary_id }.
[[nodiscard]] inline std::optional<SocialEventResult> poll_event(vise::Host host) noexcept
{
    vise::NativeCall call{};
    if (host.invoke_native(poll_event_hash, call) != VISE_OK || call.ctx.return_count < 3u)
        return std::nullopt;
    return SocialEventResult{call.return_u32(0u), call.return_u32(1u), call.return_u32(2u)};
}

// VISE::_SOCIAL_CLEAR() -> bool.
[[nodiscard]] inline std::optional<bool> clear(vise::Host host) noexcept
{
    vise::NativeCall call{};
    if (host.invoke_native(clear_hash, call) != VISE_OK || call.ctx.return_count < 1u)
        return std::nullopt;
    return call.return_bool();
}

// VISE::_SOCIAL_SNAPSHOT(out_buf, capacity) -> required byte count including NUL (or -1).
// Pass out_buf = nullptr, capacity = 0 to query required size.
[[nodiscard]] inline std::optional<int32_t> snapshot(vise::Host host, char* out_buf,
                                                     int32_t capacity) noexcept
{
    if (capacity < 0 || (!out_buf && capacity > 0))
        return std::nullopt;
    vise::NativeCall call{};
    if (!vise::builtins::detail::push_ptr(call, out_buf) || !call.push_i32(capacity))
        return std::nullopt;
    if (host.invoke_native(snapshot_hash, call) != VISE_OK || call.ctx.return_count < 1u)
        return std::nullopt;
    return call.return_i32();
}

// VISE::_SOCIAL_REMOVE(kind, id) -> bool.
[[nodiscard]] inline std::optional<bool> remove(vise::Host host, uint32_t kind,
                                                uint32_t id) noexcept
{
    vise::NativeCall call{};
    if (!call.push_u32(kind) || !call.push_u32(id))
        return std::nullopt;
    if (host.invoke_native(remove_hash, call) != VISE_OK || call.ctx.return_count < 1u)
        return std::nullopt;
    return call.return_bool();
}

[[nodiscard]] inline std::optional<bool> remove(vise::Host host, RecordKind kind,
                                                uint32_t id) noexcept
{
    return remove(host, static_cast<uint32_t>(kind), id);
}

// VISE::_SOCIAL_SET_IMAGE(post_id, image_key, u, v, w, h) -> bool.
[[nodiscard]] inline std::optional<bool> set_image(vise::Host host, uint32_t post_id,
                                                   uint64_t image_key, float u = 0.0f,
                                                   float v = 0.0f, float w = 1.0f,
                                                   float h = 1.0f) noexcept
{
    vise::NativeCall call{};
    if (!call.push_u32(post_id) || !call.push_u64(image_key) || !call.push_f32(u) ||
        !call.push_f32(v) || !call.push_f32(w) || !call.push_f32(h)) {
        return std::nullopt;
    }
    if (host.invoke_native(set_image_hash, call) != VISE_OK || call.ctx.return_count < 1u)
        return std::nullopt;
    return call.return_bool();
}

// VISE::_SOCIAL_SET_INTERACT(post_id, metadata) -> bool.
[[nodiscard]] inline std::optional<bool> set_interact(vise::Host host, uint32_t post_id,
                                                      const char* metadata) noexcept
{
    const char* safe_metadata = metadata ? metadata : "";
    vise::NativeCall call{};
    if (!call.push_u32(post_id) || !vise::builtins::detail::push_cstr(call, safe_metadata))
        return std::nullopt;
    if (host.invoke_native(set_interact_hash, call) != VISE_OK || call.ctx.return_count < 1u)
        return std::nullopt;
    return call.return_bool();
}

} // namespace vise::social

namespace vise::runtime {

inline constexpr uint64_t game_image_base_hash = 0x5649534547424153ull; // "VISEGBAS"
inline constexpr uint64_t game_memory_hash = 0x564953454D454D47ull;     // "VISEMEMG"

// VISE::_GAME_IMAGE_BASE() -> u64 load address of the game image.
[[nodiscard]] inline std::optional<uint64_t> game_image_base(vise::Host host) noexcept
{
    vise::NativeCall call{};
    if (host.invoke_native(game_image_base_hash, call) != VISE_OK || call.ctx.return_count < 1u)
        return std::nullopt;
    return call.return_u64();
}

// VISE::_GAME_MEMORY() -> free main heap memory in MiB (or -1 when unknown).
[[nodiscard]] inline std::optional<int32_t> game_memory(vise::Host host) noexcept
{
    vise::NativeCall call{};
    if (host.invoke_native(game_memory_hash, call) != VISE_OK || call.ctx.return_count < 1u)
        return std::nullopt;
    return call.return_i32();
}

} // namespace vise::runtime

namespace vise::pose {

inline constexpr uint64_t set_rotation_hash = 0x5649534550425352ull;   // "VISEPBSR"
inline constexpr uint64_t set_offset_hash = 0x564953455042534Full;     // "VISEPBSO"
inline constexpr uint64_t set_scale_hash = 0x5649534550425353ull;      // "VISEPBSS"
inline constexpr uint64_t clear_hash = 0x564953455042434Cull;          // "VISEPBCL"
inline constexpr uint64_t clear_all_hash = 0x5649534550424341ull;      // "VISEPBCA"
inline constexpr uint64_t override_count_hash = 0x5649534550424F43ull; // "VISEPBOC"
inline constexpr uint64_t bone_count_hash = 0x5649534550424354ull;     // "VISEPBCT"

// VISE::_PED_BONE_SET_ROTATION(ped, bone_index, rx, ry, rz, blend) -> bool.
[[nodiscard]] inline std::optional<bool> set_rotation(vise::Host host, vise::NativeHandle ped,
                                                      int32_t bone_index, float rx_deg,
                                                      float ry_deg, float rz_deg,
                                                      float blend = 1.0f) noexcept
{
    vise::NativeCall call{};
    if (!call.push_handle(ped) || !call.push_i32(bone_index) || !call.push_f32(rx_deg) ||
        !call.push_f32(ry_deg) || !call.push_f32(rz_deg) || !call.push_f32(blend)) {
        return std::nullopt;
    }
    if (host.invoke_native(set_rotation_hash, call) != VISE_OK || call.ctx.return_count < 1u)
        return std::nullopt;
    return call.return_bool();
}

// VISE::_PED_BONE_SET_OFFSET(ped, bone_index, ox, oy, oz, blend) -> bool.
[[nodiscard]] inline std::optional<bool> set_offset(vise::Host host, vise::NativeHandle ped,
                                                    int32_t bone_index, float ox, float oy,
                                                    float oz, float blend = 1.0f) noexcept
{
    vise::NativeCall call{};
    if (!call.push_handle(ped) || !call.push_i32(bone_index) || !call.push_f32(ox) ||
        !call.push_f32(oy) || !call.push_f32(oz) || !call.push_f32(blend)) {
        return std::nullopt;
    }
    if (host.invoke_native(set_offset_hash, call) != VISE_OK || call.ctx.return_count < 1u)
        return std::nullopt;
    return call.return_bool();
}

// VISE::_PED_BONE_SET_SCALE(ped, bone_index, sx, sy, sz, blend) -> bool.
[[nodiscard]] inline std::optional<bool> set_scale(vise::Host host, vise::NativeHandle ped,
                                                   int32_t bone_index, float sx, float sy,
                                                   float sz, float blend = 1.0f) noexcept
{
    vise::NativeCall call{};
    if (!call.push_handle(ped) || !call.push_i32(bone_index) || !call.push_f32(sx) ||
        !call.push_f32(sy) || !call.push_f32(sz) || !call.push_f32(blend)) {
        return std::nullopt;
    }
    if (host.invoke_native(set_scale_hash, call) != VISE_OK || call.ctx.return_count < 1u)
        return std::nullopt;
    return call.return_bool();
}

// VISE::_PED_BONE_CLEAR(ped, bone_index) -> bool.
[[nodiscard]] inline std::optional<bool> clear(vise::Host host, vise::NativeHandle ped,
                                               int32_t bone_index) noexcept
{
    vise::NativeCall call{};
    if (!call.push_handle(ped) || !call.push_i32(bone_index))
        return std::nullopt;
    if (host.invoke_native(clear_hash, call) != VISE_OK || call.ctx.return_count < 1u)
        return std::nullopt;
    return call.return_bool();
}

// VISE::_PED_BONE_CLEAR_ALL(ped) -> bool.
[[nodiscard]] inline std::optional<bool> clear_all(vise::Host host,
                                                   vise::NativeHandle ped) noexcept
{
    vise::NativeCall call{};
    if (!call.push_handle(ped))
        return std::nullopt;
    if (host.invoke_native(clear_all_hash, call) != VISE_OK || call.ctx.return_count < 1u)
        return std::nullopt;
    return call.return_bool();
}

// VISE::_PED_BONE_OVERRIDE_COUNT(ped) -> i32.
[[nodiscard]] inline std::optional<int32_t> override_count(vise::Host host,
                                                           vise::NativeHandle ped) noexcept
{
    vise::NativeCall call{};
    if (!call.push_handle(ped))
        return std::nullopt;
    if (host.invoke_native(override_count_hash, call) != VISE_OK || call.ctx.return_count < 1u)
        return std::nullopt;
    return call.return_i32();
}

// VISE::_PED_BONE_COUNT(ped) -> i32.
[[nodiscard]] inline std::optional<int32_t> bone_count(vise::Host host,
                                                       vise::NativeHandle ped) noexcept
{
    vise::NativeCall call{};
    if (!call.push_handle(ped))
        return std::nullopt;
    if (host.invoke_native(bone_count_hash, call) != VISE_OK || call.ctx.return_count < 1u)
        return std::nullopt;
    return call.return_i32();
}

} // namespace vise::pose

namespace vise::weapon {

inline constexpr uint64_t info_count_hash = 0x5649534557494354ull;     // "VISEWICT"
inline constexpr uint64_t info_hash_at_hash = 0x5649534557494841ull;   // "VISEWIHA"
inline constexpr uint64_t info_get_u32_hash = 0x5649534557494755ull;   // "VISEWIGU"
inline constexpr uint64_t info_set_u32_hash = 0x5649534557495355ull;   // "VISEWISU"
inline constexpr uint64_t info_reset_hash = 0x5649534557495253ull;     // "VISEWIRS"
inline constexpr uint64_t info_reset_all_hash = 0x5649534557495241ull; // "VISEWIRA"

// VISE::_WEAPON_INFO_COUNT() -> i32.
[[nodiscard]] inline std::optional<int32_t> info_count(vise::Host host) noexcept
{
    vise::NativeCall call{};
    if (host.invoke_native(info_count_hash, call) != VISE_OK || call.ctx.return_count < 1u)
        return std::nullopt;
    return call.return_i32();
}

// VISE::_WEAPON_INFO_HASH_AT(index) -> u32.
[[nodiscard]] inline std::optional<uint32_t> info_hash_at(vise::Host host, int32_t index) noexcept
{
    vise::NativeCall call{};
    if (!call.push_i32(index))
        return std::nullopt;
    if (host.invoke_native(info_hash_at_hash, call) != VISE_OK || call.ctx.return_count < 1u)
        return std::nullopt;
    return call.return_u32();
}

// VISE::_WEAPON_INFO_GET_U32(weapon_hash, field_hash) -> (found, value).
[[nodiscard]] inline std::optional<uint32_t> info_get_u32(vise::Host host, uint32_t weapon_hash,
                                                          uint32_t field_hash) noexcept
{
    vise::NativeCall call{};
    if (!call.push_u32(weapon_hash) || !call.push_u32(field_hash))
        return std::nullopt;
    if (host.invoke_native(info_get_u32_hash, call) != VISE_OK || call.ctx.return_count < 2u ||
        !call.return_bool(0u)) {
        return std::nullopt;
    }
    return call.return_u32(1u);
}

// VISE::_WEAPON_INFO_SET_U32(weapon_hash, field_hash, value) -> bool.
[[nodiscard]] inline std::optional<bool> info_set_u32(vise::Host host, uint32_t weapon_hash,
                                                      uint32_t field_hash,
                                                      uint32_t value) noexcept
{
    vise::NativeCall call{};
    if (!call.push_u32(weapon_hash) || !call.push_u32(field_hash) || !call.push_u32(value))
        return std::nullopt;
    if (host.invoke_native(info_set_u32_hash, call) != VISE_OK || call.ctx.return_count < 1u)
        return std::nullopt;
    return call.return_bool();
}

// VISE::_WEAPON_INFO_RESET(weapon_hash, field_hash) -> bool.
[[nodiscard]] inline std::optional<bool> info_reset(vise::Host host, uint32_t weapon_hash,
                                                    uint32_t field_hash) noexcept
{
    vise::NativeCall call{};
    if (!call.push_u32(weapon_hash) || !call.push_u32(field_hash))
        return std::nullopt;
    if (host.invoke_native(info_reset_hash, call) != VISE_OK || call.ctx.return_count < 1u)
        return std::nullopt;
    return call.return_bool();
}

// VISE::_WEAPON_INFO_RESET_ALL(weapon_hash = 0) -> bool (0 resets all weapons).
[[nodiscard]] inline std::optional<bool> info_reset_all(vise::Host host,
                                                        uint32_t weapon_hash = 0u) noexcept
{
    vise::NativeCall call{};
    if (!call.push_u32(weapon_hash))
        return std::nullopt;
    if (host.invoke_native(info_reset_all_hash, call) != VISE_OK || call.ctx.return_count < 1u)
        return std::nullopt;
    return call.return_bool();
}

} // namespace vise::weapon

namespace vise::pools {

inline constexpr uint64_t get_capacity_hash = 0x56495345504C4350ull;    // "VISEPLCP"
inline constexpr uint64_t get_count_hash = 0x56495345504C4354ull;       // "VISEPLCT"
inline constexpr uint64_t snapshot_hash = 0x56495345504C534Eull;        // "VISEPLSN"
inline constexpr uint64_t snapshot_at_hash = 0x56495345504C5341ull;     // "VISEPLSA"
inline constexpr uint64_t find_nearest_hash = 0x56495345504C464Eull;    // "VISEPLFN"
inline constexpr uint64_t count_in_radius_hash = 0x56495345504C4352ull; // "VISEPLCR"

enum class Kind : int32_t {
    ped = 0,
    vehicle = 1,
    object = 2,
};

// VISE::_POOL_GET_CAPACITY(kind) -> i32 slot capacity (0 on invalid/unready pool).
[[nodiscard]] inline std::optional<int32_t> get_capacity(vise::Host host, int32_t kind) noexcept
{
    vise::NativeCall call{};
    if (!call.push_i32(kind))
        return std::nullopt;
    if (host.invoke_native(get_capacity_hash, call) != VISE_OK || call.ctx.return_count < 1u)
        return std::nullopt;
    return call.return_i32();
}

[[nodiscard]] inline std::optional<int32_t> get_capacity(vise::Host host, Kind kind) noexcept
{
    return get_capacity(host, static_cast<int32_t>(kind));
}

// VISE::_POOL_GET_COUNT(kind) -> i32 count of live valid entities in pool.
[[nodiscard]] inline std::optional<int32_t> get_count(vise::Host host, int32_t kind) noexcept
{
    vise::NativeCall call{};
    if (!call.push_i32(kind))
        return std::nullopt;
    if (host.invoke_native(get_count_hash, call) != VISE_OK || call.ctx.return_count < 1u)
        return std::nullopt;
    return call.return_i32();
}

[[nodiscard]] inline std::optional<int32_t> get_count(vise::Host host, Kind kind) noexcept
{
    return get_count(host, static_cast<int32_t>(kind));
}

// VISE::_POOL_SNAPSHOT(kind) -> i32 count captured in the thread-local snapshot.
[[nodiscard]] inline std::optional<int32_t> snapshot(vise::Host host, int32_t kind) noexcept
{
    vise::NativeCall call{};
    if (!call.push_i32(kind))
        return std::nullopt;
    if (host.invoke_native(snapshot_hash, call) != VISE_OK || call.ctx.return_count < 1u)
        return std::nullopt;
    return call.return_i32();
}

[[nodiscard]] inline std::optional<int32_t> snapshot(vise::Host host, Kind kind) noexcept
{
    return snapshot(host, static_cast<int32_t>(kind));
}

// VISE::_POOL_SNAPSHOT_AT(kind, index) -> 16-byte entity handle (invalid/zero if out of range).
[[nodiscard]] inline std::optional<vise::NativeHandle>
snapshot_at(vise::Host host, int32_t kind, int32_t index) noexcept
{
    vise::NativeCall call{};
    if (!call.push_i32(kind) || !call.push_i32(index))
        return std::nullopt;
    if (host.invoke_native(snapshot_at_hash, call) != VISE_OK || call.ctx.return_count < 2u)
        return std::nullopt;
    return call.return_handle(0u);
}

[[nodiscard]] inline std::optional<vise::NativeHandle>
snapshot_at(vise::Host host, Kind kind, int32_t index) noexcept
{
    return snapshot_at(host, static_cast<int32_t>(kind), index);
}

// VISE::_POOL_FIND_NEAREST(kind, x, y, z, max_radius, exclude) -> 16-byte entity handle.
[[nodiscard]] inline std::optional<vise::NativeHandle>
find_nearest(vise::Host host, int32_t kind, vise::Vec3 position, float max_radius,
             vise::NativeHandle exclude = {}) noexcept
{
    vise::NativeCall call{};
    if (!call.push_i32(kind) || !call.push_f32(position.x) || !call.push_f32(position.y) ||
        !call.push_f32(position.z) || !call.push_f32(max_radius) || !call.push_handle(exclude)) {
        return std::nullopt;
    }
    if (host.invoke_native(find_nearest_hash, call) != VISE_OK || call.ctx.return_count < 2u)
        return std::nullopt;
    return call.return_handle(0u);
}

[[nodiscard]] inline std::optional<vise::NativeHandle>
find_nearest(vise::Host host, Kind kind, vise::Vec3 position, float max_radius,
             vise::NativeHandle exclude = {}) noexcept
{
    return find_nearest(host, static_cast<int32_t>(kind), position, max_radius, exclude);
}

// VISE::_POOL_COUNT_IN_RADIUS(kind, x, y, z, radius) -> i32 count of live valid entities in sphere.
[[nodiscard]] inline std::optional<int32_t>
count_in_radius(vise::Host host, int32_t kind, vise::Vec3 position, float radius) noexcept
{
    vise::NativeCall call{};
    if (!call.push_i32(kind) || !call.push_f32(position.x) || !call.push_f32(position.y) ||
        !call.push_f32(position.z) || !call.push_f32(radius)) {
        return std::nullopt;
    }
    if (host.invoke_native(count_in_radius_hash, call) != VISE_OK || call.ctx.return_count < 1u)
        return std::nullopt;
    return call.return_i32();
}

[[nodiscard]] inline std::optional<int32_t>
count_in_radius(vise::Host host, Kind kind, vise::Vec3 position, float radius) noexcept
{
    return count_in_radius(host, static_cast<int32_t>(kind), position, radius);
}

} // namespace vise::pools

namespace vise::weather {

inline constexpr uint64_t type_count_hash = 0x5649534557544354ull;             // "VISEWTCT"
inline constexpr uint64_t type_at_hash = 0x5649534557544154ull;                // "VISEWTAT"
inline constexpr uint64_t get_snow_override_hash = 0x5649534557534E47ull;      // "VISEWSNG"
inline constexpr uint64_t set_snow_override_hash = 0x5649534557534E53ull;      // "VISEWSNS"
inline constexpr uint64_t clear_snow_override_hash = 0x5649534557534E43ull;    // "VISEWSNC"
inline constexpr uint64_t get_wetness_hash = 0x5649534557575447ull;            // "VISEWWTG"
inline constexpr uint64_t set_wetness_override_hash = 0x5649534557575453ull;   // "VISEWWTS"
inline constexpr uint64_t clear_wetness_override_hash = 0x5649534557575443ull; // "VISEWWTC"
inline constexpr uint64_t wind_set_dir_override_hash = 0x56495345574E4453ull;  // "VISEWNDS"
inline constexpr uint64_t wind_clear_dir_override_hash = 0x56495345574E4443ull;// "VISEWNDC"
inline constexpr uint64_t clock_get_ms_per_min_hash = 0x56495345434C4D47ull;   // "VISECLMG"
inline constexpr uint64_t clock_set_ms_per_min_hash = 0x56495345434C4D53ull;   // "VISECLMS"

// VISE::_WEATHER_TYPE_COUNT() -> i32 count of live loaded weather types.
[[nodiscard]] inline std::optional<int32_t> type_count(vise::Host host) noexcept
{
    vise::NativeCall call{};
    if (host.invoke_native(type_count_hash, call) != VISE_OK || call.ctx.return_count < 1u)
        return std::nullopt;
    return call.return_i32();
}

// VISE::_WEATHER_TYPE_AT(index) -> u32 weather JOAAT32 hash (0 if out of range).
[[nodiscard]] inline std::optional<uint32_t> type_at(vise::Host host, int32_t index) noexcept
{
    vise::NativeCall call{};
    if (!call.push_i32(index))
        return std::nullopt;
    if (host.invoke_native(type_at_hash, call) != VISE_OK || call.ctx.return_count < 1u)
        return std::nullopt;
    return call.return_u32();
}

// VISE::_WEATHER_GET_SNOW_OVERRIDE() -> f32 snow override (< 0 when inactive).
[[nodiscard]] inline std::optional<float> get_snow_override(vise::Host host) noexcept
{
    vise::NativeCall call{};
    if (host.invoke_native(get_snow_override_hash, call) != VISE_OK || call.ctx.return_count < 1u)
        return std::nullopt;
    return call.return_f32();
}

// VISE::_WEATHER_SET_SNOW_OVERRIDE(level) -> bool (clamped/validated [0.0, 1.0]).
[[nodiscard]] inline std::optional<bool> set_snow_override(vise::Host host, float level) noexcept
{
    vise::NativeCall call{};
    if (!call.push_f32(level))
        return std::nullopt;
    if (host.invoke_native(set_snow_override_hash, call) != VISE_OK || call.ctx.return_count < 1u)
        return std::nullopt;
    return call.return_bool();
}

// VISE::_WEATHER_CLEAR_SNOW_OVERRIDE() -> bool.
[[nodiscard]] inline std::optional<bool> clear_snow_override(vise::Host host) noexcept
{
    vise::NativeCall call{};
    if (host.invoke_native(clear_snow_override_hash, call) != VISE_OK ||
        call.ctx.return_count < 1u) {
        return std::nullopt;
    }
    return call.return_bool();
}

// VISE::_WEATHER_GET_WETNESS() -> f32 live surface wetness.
[[nodiscard]] inline std::optional<float> get_wetness(vise::Host host) noexcept
{
    vise::NativeCall call{};
    if (host.invoke_native(get_wetness_hash, call) != VISE_OK || call.ctx.return_count < 1u)
        return std::nullopt;
    return call.return_f32();
}

// VISE::_WEATHER_SET_WETNESS_OVERRIDE(level) -> bool ([0.0, 1.0]).
[[nodiscard]] inline std::optional<bool> set_wetness_override(vise::Host host,
                                                              float level) noexcept
{
    vise::NativeCall call{};
    if (!call.push_f32(level))
        return std::nullopt;
    if (host.invoke_native(set_wetness_override_hash, call) != VISE_OK ||
        call.ctx.return_count < 1u) {
        return std::nullopt;
    }
    return call.return_bool();
}

// VISE::_WEATHER_CLEAR_WETNESS_OVERRIDE() -> bool.
[[nodiscard]] inline std::optional<bool> clear_wetness_override(vise::Host host) noexcept
{
    vise::NativeCall call{};
    if (host.invoke_native(clear_wetness_override_hash, call) != VISE_OK ||
        call.ctx.return_count < 1u) {
        return std::nullopt;
    }
    return call.return_bool();
}

// VISE::_WIND_SET_DIRECTION_OVERRIDE(x, y, z) -> bool (normalized by core).
[[nodiscard]] inline std::optional<bool> set_wind_direction_override(vise::Host host, float x,
                                                                     float y, float z) noexcept
{
    vise::NativeCall call{};
    if (!call.push_f32(x) || !call.push_f32(y) || !call.push_f32(z))
        return std::nullopt;
    if (host.invoke_native(wind_set_dir_override_hash, call) != VISE_OK ||
        call.ctx.return_count < 1u) {
        return std::nullopt;
    }
    return call.return_bool();
}

[[nodiscard]] inline std::optional<bool> set_wind_direction_override(vise::Host host,
                                                                     vise::Vec3 dir) noexcept
{
    return set_wind_direction_override(host, dir.x, dir.y, dir.z);
}

// VISE::_WIND_CLEAR_DIRECTION_OVERRIDE() -> bool.
[[nodiscard]] inline std::optional<bool> clear_wind_direction_override(vise::Host host) noexcept
{
    vise::NativeCall call{};
    if (host.invoke_native(wind_clear_dir_override_hash, call) != VISE_OK ||
        call.ctx.return_count < 1u) {
        return std::nullopt;
    }
    return call.return_bool();
}

// VISE::_CLOCK_GET_MS_PER_MINUTE() -> i32 real milliseconds per game minute.
[[nodiscard]] inline std::optional<int32_t> clock_get_ms_per_minute(vise::Host host) noexcept
{
    vise::NativeCall call{};
    if (host.invoke_native(clock_get_ms_per_min_hash, call) != VISE_OK ||
        call.ctx.return_count < 1u) {
        return std::nullopt;
    }
    return call.return_i32();
}

// VISE::_CLOCK_SET_MS_PER_MINUTE(ms) -> bool (100..600000, or 0 to restore stock).
[[nodiscard]] inline std::optional<bool> clock_set_ms_per_minute(vise::Host host,
                                                                 int32_t ms) noexcept
{
    vise::NativeCall call{};
    if (!call.push_i32(ms))
        return std::nullopt;
    if (host.invoke_native(clock_set_ms_per_min_hash, call) != VISE_OK ||
        call.ctx.return_count < 1u) {
        return std::nullopt;
    }
    return call.return_bool();
}

} // namespace vise::weather

namespace vise::law {

inline constexpr uint64_t get_ped_state_hash = 0x564953454C415753ull;       // "VISELAWS"
inline constexpr uint64_t get_ped_flags_hash = 0x564953454C415746ull;       // "VISELAWF"
inline constexpr uint64_t set_ped_flag_hash = 0x564953454C415742ull;        // "VISELAWB"
inline constexpr uint64_t get_max_wanted_hash = 0x564953454C41574Dull;      // "VISELAWM"
inline constexpr uint64_t get_threat_state_hash = 0x564953454C415754ull;    // "VISELAWT"
inline constexpr uint64_t get_ped_incident_id_hash = 0x564953454C415749ull; // "VISELAWI"

struct PedLawState {
    int32_t wanted_level = 0;
    int32_t wanted_score = 0;
    int32_t num_pursuers = 0;
};

// VISE::_LAW_GET_PED_STATE(ped) -> { wanted_level, wanted_score, num_pursuers } (nullopt if absent).
[[nodiscard]] inline std::optional<PedLawState> get_ped_state(vise::Host host,
                                                              vise::NativeHandle ped) noexcept
{
    vise::NativeCall call{};
    if (!call.push_handle(ped))
        return std::nullopt;
    if (host.invoke_native(get_ped_state_hash, call) != VISE_OK || call.ctx.return_count < 4u ||
        !call.return_bool(0u)) {
        return std::nullopt;
    }
    return PedLawState{call.return_i32(1u), call.return_i32(2u), call.return_i32(3u)};
}

// VISE::_LAW_GET_PED_FLAGS(ped) -> u32 m_lawFlags (nullopt if absent).
[[nodiscard]] inline std::optional<uint32_t> get_ped_flags(vise::Host host,
                                                           vise::NativeHandle ped) noexcept
{
    vise::NativeCall call{};
    if (!call.push_handle(ped))
        return std::nullopt;
    if (host.invoke_native(get_ped_flags_hash, call) != VISE_OK || call.ctx.return_count < 2u ||
        !call.return_bool(0u)) {
        return std::nullopt;
    }
    return call.return_u32(1u);
}

// VISE::_LAW_SET_PED_FLAG(ped, bit_index, enabled) -> bool (12 verified bits only).
[[nodiscard]] inline std::optional<bool> set_ped_flag(vise::Host host, vise::NativeHandle ped,
                                                      int32_t bit_index, bool enabled) noexcept
{
    vise::NativeCall call{};
    if (!call.push_handle(ped) || !call.push_i32(bit_index) || !call.push_bool(enabled))
        return std::nullopt;
    if (host.invoke_native(set_ped_flag_hash, call) != VISE_OK || call.ctx.return_count < 1u)
        return std::nullopt;
    return call.return_bool();
}

// VISE::_LAW_GET_MAX_WANTED() -> i32 max wanted stars (0..6, or -1 if unavailable).
[[nodiscard]] inline std::optional<int32_t> get_max_wanted(vise::Host host) noexcept
{
    vise::NativeCall call{};
    if (host.invoke_native(get_max_wanted_hash, call) != VISE_OK || call.ctx.return_count < 1u)
        return std::nullopt;
    return call.return_i32();
}

// VISE::_LAW_GET_THREAT_STATE(ped) -> i32 threat state (-1 if unavailable).
[[nodiscard]] inline std::optional<int32_t> get_threat_state(vise::Host host,
                                                             vise::NativeHandle ped) noexcept
{
    vise::NativeCall call{};
    if (!call.push_handle(ped))
        return std::nullopt;
    if (host.invoke_native(get_threat_state_hash, call) != VISE_OK || call.ctx.return_count < 1u)
        return std::nullopt;
    return call.return_i32();
}

// VISE::_LAW_GET_PED_INCIDENT_ID(ped) -> i32 active law incident id (0 if none).
[[nodiscard]] inline std::optional<int32_t> get_ped_incident_id(vise::Host host,
                                                                vise::NativeHandle ped) noexcept
{
    vise::NativeCall call{};
    if (!call.push_handle(ped))
        return std::nullopt;
    if (host.invoke_native(get_ped_incident_id_hash, call) != VISE_OK ||
        call.ctx.return_count < 1u) {
        return std::nullopt;
    }
    return call.return_i32();
}

} // namespace vise::law

namespace vise::doors {

inline constexpr uint64_t get_count_hash = 0x5649534544524354ull;    // "VISEDRCT"
inline constexpr uint64_t snapshot_hash = 0x564953454452534Eull;     // "VISEDRSN"
inline constexpr uint64_t snapshot_at_hash = 0x5649534544525341ull;  // "VISEDRSA"
inline constexpr uint64_t get_info_hash = 0x564953454452494Eull;     // "VISEDRIN"
inline constexpr uint64_t get_pos_hash = 0x5649534544525053ull;      // "VISEDRPS"
inline constexpr uint64_t find_nearest_hash = 0x564953454452464Eull; // "VISEDRFN"

struct DoorInfo {
    uint32_t flags = 0u;
    float open_ratio = 0.0f;
    float target_ratio = 0.0f;

    [[nodiscard]] constexpr bool locked() const noexcept { return (flags & 0x1u) != 0u; }
    [[nodiscard]] constexpr bool broken() const noexcept { return (flags & 0x280000u) == 0x80000u; }
    [[nodiscard]] constexpr bool permanently_locked() const noexcept
    {
        return flags == 0x01000001u;
    }
};

// VISE::_DOOR_GET_COUNT() -> i32 live valid world door count.
[[nodiscard]] inline std::optional<int32_t> get_count(vise::Host host) noexcept
{
    vise::NativeCall call{};
    if (host.invoke_native(get_count_hash, call) != VISE_OK || call.ctx.return_count < 1u)
        return std::nullopt;
    return call.return_i32();
}

// VISE::_DOOR_SNAPSHOT() -> i32 count captured into calling thread's snapshot.
[[nodiscard]] inline std::optional<int32_t> snapshot(vise::Host host) noexcept
{
    vise::NativeCall call{};
    if (host.invoke_native(snapshot_hash, call) != VISE_OK || call.ctx.return_count < 1u)
        return std::nullopt;
    return call.return_i32();
}

// VISE::_DOOR_SNAPSHOT_AT(index) -> u64 door id (0 if out of range).
[[nodiscard]] inline std::optional<uint64_t> snapshot_at(vise::Host host, int32_t index) noexcept
{
    vise::NativeCall call{};
    if (!call.push_i32(index))
        return std::nullopt;
    if (host.invoke_native(snapshot_at_hash, call) != VISE_OK || call.ctx.return_count < 1u)
        return std::nullopt;
    return call.return_u64();
}

// VISE::_DOOR_GET_INFO(door_id) -> { flags, open_ratio, target_ratio } (nullopt if not found).
[[nodiscard]] inline std::optional<DoorInfo> get_info(vise::Host host, uint64_t door_id) noexcept
{
    vise::NativeCall call{};
    if (!call.push_u64(door_id))
        return std::nullopt;
    if (host.invoke_native(get_info_hash, call) != VISE_OK || call.ctx.return_count < 4u ||
        !call.return_bool(0u)) {
        return std::nullopt;
    }
    return DoorInfo{call.return_u32(1u), call.return_f32(2u), call.return_f32(3u)};
}

// VISE::_DOOR_GET_POS(door_id) -> world position (nullopt if unstreamed/not found).
[[nodiscard]] inline std::optional<vise::Vec3> get_pos(vise::Host host, uint64_t door_id) noexcept
{
    vise::NativeCall call{};
    if (!call.push_u64(door_id))
        return std::nullopt;
    if (host.invoke_native(get_pos_hash, call) != VISE_OK || call.ctx.return_count < 3u ||
        !call.return_bool(0u)) {
        return std::nullopt;
    }
    return call.return_vec3(1u);
}

// VISE::_DOOR_FIND_NEAREST(x, y, z, max_radius) -> u64 closest streamed door id (0 if none).
[[nodiscard]] inline std::optional<uint64_t> find_nearest(vise::Host host, vise::Vec3 position,
                                                          float max_radius) noexcept
{
    vise::NativeCall call{};
    if (!call.push_f32(position.x) || !call.push_f32(position.y) || !call.push_f32(position.z) ||
        !call.push_f32(max_radius)) {
        return std::nullopt;
    }
    if (host.invoke_native(find_nearest_hash, call) != VISE_OK || call.ctx.return_count < 1u)
        return std::nullopt;
    return call.return_u64();
}

} // namespace vise::doors
