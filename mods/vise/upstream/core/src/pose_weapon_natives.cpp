#include <vise/pose_weapon_natives.hpp>

#include <array>
#include <cmath>
#include <cstring>
#include <limits>
#include <vector>

#ifdef _WIN32
#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#ifndef NOMINMAX
#define NOMINMAX
#endif
#include <windows.h>
#endif

namespace vise::core {
namespace {

constexpr uintptr_t kMinValidPtr = 0x10000u;
#ifdef _WIN32
constexpr uintptr_t kMaxValidPtr = 0x00007FFFFFFEFFFFull;
#else
constexpr uintptr_t kMaxValidPtr = 0x00FFFFFFFFFFFFFFull;
#endif
constexpr uint32_t kMaxWeaponCatalogRows = kWeaponMaxCatalogRows; // 4096
constexpr float kDegToRad = 0.0174532925199432957692f;

struct GuardedMemcpyArgs {
    void* dst = nullptr;
    const void* src = nullptr;
    std::size_t size = 0u;
};

void guarded_memcpy_thunk(void* user)
{
    auto& args = *static_cast<GuardedMemcpyArgs*>(user);
    std::memcpy(args.dst, args.src, args.size);
}

#ifdef _WIN32
bool range_has_protection(uintptr_t addr, std::size_t size, DWORD required_mask) noexcept
{
    if (addr < kMinValidPtr || size == 0u ||
        addr > std::numeric_limits<uintptr_t>::max() - size) {
        return false;
    }
    uintptr_t cursor = addr;
    const uintptr_t end = addr + size;
    while (cursor < end) {
        MEMORY_BASIC_INFORMATION mbi{};
        if (!::VirtualQuery(reinterpret_cast<const void*>(cursor), &mbi, sizeof(mbi)))
            return false;
        if (mbi.State != MEM_COMMIT || (mbi.Protect & (PAGE_GUARD | PAGE_NOACCESS)) != 0u ||
            (mbi.Protect & required_mask) == 0u) {
            return false;
        }
        const uintptr_t region_end =
            reinterpret_cast<uintptr_t>(mbi.BaseAddress) + mbi.RegionSize;
        if (region_end <= cursor)
            return false;
        cursor = region_end;
    }
    return true;
}
#endif

bool range_ok(uintptr_t addr, std::size_t size) noexcept
{
    if (size == 0u || addr < kMinValidPtr || addr > kMaxValidPtr)
        return false;
    return size - 1u <= kMaxValidPtr - addr;
}

bool canonical_obj(uintptr_t addr) noexcept
{
    return range_ok(addr, sizeof(uintptr_t)) && (addr & 7u) == 0u;
}

template <typename T>
bool read_val(WeaponInfoMemoryReadFn fn, uintptr_t addr, T& out) noexcept
{
    return fn && range_ok(addr, sizeof(T)) && fn(addr, &out, sizeof(T));
}

template <typename T>
bool write_val(WeaponInfoMemoryWriteFn fn, uintptr_t addr, const T& value) noexcept
{
    return fn && range_ok(addr, sizeof(T)) && fn(addr, &value, sizeof(T));
}

WeaponInfoMemoryReadFn effective_read(const PoseWeaponNativesState& state) noexcept
{
    return state.read_bytes ? state.read_bytes : &default_weapon_info_read;
}

WeaponInfoMemoryWriteFn effective_write(const PoseWeaponNativesState& state) noexcept
{
    return state.write_bytes ? state.write_bytes : &default_weapon_info_write;
}

bool ready_for_call(const PoseWeaponNativesState* state) noexcept
{
    if (!state || state->disabled.load(std::memory_order_acquire))
        return false;
    if (state->thread_ready && !state->thread_ready())
        return false;
    return true;
}

bool valid_handle_args(const NativeCallContext& ctx, uint64_t& lo, uint64_t& hi) noexcept
{
    if (ctx.arg_count < 2u)
        return false;
    lo = ctx.args[0];
    hi = ctx.args[1];
    return lo != 0u || hi != 0u;
}

bool pose_api_ready(const PoseWeaponNativesState& state) noexcept
{
    const auto* api = state.pose_api;
    if (!api || !api->base.ctx || !api->set_override_handle || !api->clear_ped_handle ||
        !api->clear_bone_handle) {
        return false;
    }
    if (api->base.is_hook_active && api->base.is_hook_active(api->base.ctx) == 0)
        return false;
    return state.pose_owner_tag != 0u;
}

vise_anim_pose_override_v1 build_override_from_cache(uint32_t bone,
                                                     const PoseBoneChannelCache& cache) noexcept
{
    vise_anim_pose_override_v1 ov{};
    ov.size = static_cast<uint32_t>(sizeof(vise_anim_pose_override_v1));
    ov.bone = bone;
    ov.weight = cache.weight;
    ov.ttl_ms = 0;
    if (cache.has_rotation) {
        ov.flags |= VISE_ANIM_POSE_WRITE_ROTATION;
        ov.rot_x = cache.rotation.x;
        ov.rot_y = cache.rotation.y;
        ov.rot_z = cache.rotation.z;
        ov.rot_w = cache.rotation.w;
    }
    if (cache.has_translation) {
        ov.flags |= VISE_ANIM_POSE_WRITE_TRANSLATION;
        ov.pos_x = cache.translation.x;
        ov.pos_y = cache.translation.y;
        ov.pos_z = cache.translation.z;
    }
    if (cache.has_scale) {
        ov.flags |= VISE_ANIM_POSE_WRITE_SCALE;
        ov.scale_x = cache.scale.x;
        ov.scale_y = cache.scale.y;
        ov.scale_z = cache.scale.z;
    }
    return ov;
}

void erase_ped_from_cache_locked(PoseWeaponNativesState& state, uint64_t ped_lo, uint64_t ped_hi) noexcept
{
    for (auto it = state.pose_channels.begin(); it != state.pose_channels.end();) {
        if (it->first.ped_lo == ped_lo && it->first.ped_hi == ped_hi)
            it = state.pose_channels.erase(it);
        else
            ++it;
    }
}

enum class PoseChannelKind : uint8_t { rotation = 0, offset = 1, scale = 2 };

vise_status_t ped_bone_set_channel_native(PoseWeaponNativesState* state,
                                          NativeCallContext& ctx,
                                          PoseChannelKind kind) noexcept
{
    ctx.set_return_u64(0u);
    if (!ready_for_call(state))
        return VISE_ERR_UNAVAILABLE;
    if (!pose_api_ready(*state))
        return VISE_OK;
    uint64_t ped_lo = 0u, ped_hi = 0u;
    if (!valid_handle_args(ctx, ped_lo, ped_hi) || ctx.arg_count < 7u)
        return VISE_OK;
    const int32_t bone_index = ctx.arg_i32(2u);
    const float v0 = ctx.arg_f32(3u);
    const float v1 = ctx.arg_f32(4u);
    const float v2 = ctx.arg_f32(5u);
    const float blend = ctx.arg_f32(6u);
    if (bone_index < 0 || !std::isfinite(v0) || !std::isfinite(v1) || !std::isfinite(v2) ||
        !std::isfinite(blend) || blend < 0.0f || blend > 1.0f) {
        return VISE_OK;
    }

    try {
        const PosePedBoneKey key{ped_lo, ped_hi, static_cast<uint32_t>(bone_index)};
        PoseBoneChannelCache merged{};
        {
            std::lock_guard<std::mutex> lock(state->pose_mutex);
            if (state->count_ped_overrides != nullptr) {
                uint32_t live_count = 0u;
                if (state->count_ped_overrides(state->count_ped_overrides_user, ped_lo, ped_hi,
                                               &live_count) == VISE_OK &&
                    live_count == 0u) {
                    erase_ped_from_cache_locked(*state, ped_lo, ped_hi);
                }
            }
            if (const auto it = state->pose_channels.find(key); it != state->pose_channels.end())
                merged = it->second;
        }

        merged.weight = blend;
        switch (kind) {
        case PoseChannelKind::rotation:
            merged.has_rotation = true;
            merged.rotation = pose_euler_deg_to_quat(v0, v1, v2);
            break;
        case PoseChannelKind::offset:
            merged.has_translation = true;
            merged.translation = PoseVec3{v0, v1, v2};
            break;
        case PoseChannelKind::scale:
            merged.has_scale = true;
            merged.scale = PoseVec3{v0, v1, v2};
            break;
        }

        const vise_anim_pose_override_v1 ov = build_override_from_cache(key.bone, merged);
        const vise_status_t st = state->pose_api->set_override_handle(
            state->pose_api->base.ctx, ped_lo, ped_hi, state->pose_owner_tag, &ov);
        if (st != VISE_OK)
            return VISE_OK;

        {
            std::lock_guard<std::mutex> lock(state->pose_mutex);
            state->pose_channels[key] = merged;
        }
        ctx.set_return_u64(1u);
        return VISE_OK;
    } catch (...) {
        return VISE_ERR_OUT_OF_MEMORY;
    }
}

vise_status_t ped_bone_set_rotation_native(void* user, NativeCallContext& ctx) noexcept
{
    return ped_bone_set_channel_native(static_cast<PoseWeaponNativesState*>(user), ctx,
                                       PoseChannelKind::rotation);
}

vise_status_t ped_bone_set_offset_native(void* user, NativeCallContext& ctx) noexcept
{
    return ped_bone_set_channel_native(static_cast<PoseWeaponNativesState*>(user), ctx,
                                       PoseChannelKind::offset);
}

vise_status_t ped_bone_set_scale_native(void* user, NativeCallContext& ctx) noexcept
{
    return ped_bone_set_channel_native(static_cast<PoseWeaponNativesState*>(user), ctx,
                                       PoseChannelKind::scale);
}

vise_status_t ped_bone_clear_native(void* user, NativeCallContext& ctx) noexcept
{
    ctx.set_return_u64(0u);
    auto* const state = static_cast<PoseWeaponNativesState*>(user);
    if (!ready_for_call(state))
        return VISE_ERR_UNAVAILABLE;
    if (!pose_api_ready(*state))
        return VISE_OK;
    uint64_t ped_lo = 0u, ped_hi = 0u;
    if (!valid_handle_args(ctx, ped_lo, ped_hi) || ctx.arg_count < 3u)
        return VISE_OK;
    const int32_t bone_index = ctx.arg_i32(2u);
    if (bone_index < 0)
        return VISE_OK;

    const vise_status_t st = state->pose_api->clear_bone_handle(
        state->pose_api->base.ctx, ped_lo, ped_hi, static_cast<uint32_t>(bone_index));
    if (st != VISE_OK)
        return VISE_OK;

    try {
        std::lock_guard<std::mutex> lock(state->pose_mutex);
        state->pose_channels.erase(PosePedBoneKey{ped_lo, ped_hi, static_cast<uint32_t>(bone_index)});
    } catch (...) {
    }
    ctx.set_return_u64(1u);
    return VISE_OK;
}

vise_status_t ped_bone_clear_all_native(void* user, NativeCallContext& ctx) noexcept
{
    ctx.set_return_u64(0u);
    auto* const state = static_cast<PoseWeaponNativesState*>(user);
    if (!ready_for_call(state))
        return VISE_ERR_UNAVAILABLE;
    if (!pose_api_ready(*state))
        return VISE_OK;
    uint64_t ped_lo = 0u, ped_hi = 0u;
    if (!valid_handle_args(ctx, ped_lo, ped_hi))
        return VISE_OK;

    const vise_status_t st =
        state->pose_api->clear_ped_handle(state->pose_api->base.ctx, ped_lo, ped_hi);
    if (st != VISE_OK)
        return VISE_OK;

    try {
        std::lock_guard<std::mutex> lock(state->pose_mutex);
        erase_ped_from_cache_locked(*state, ped_lo, ped_hi);
    } catch (...) {
    }
    ctx.set_return_u64(1u);
    return VISE_OK;
}

vise_status_t ped_bone_override_count_native(void* user, NativeCallContext& ctx) noexcept
{
    ctx.set_return_i32(-1);
    auto* const state = static_cast<PoseWeaponNativesState*>(user);
    if (!ready_for_call(state))
        return VISE_ERR_UNAVAILABLE;
    if (!pose_api_ready(*state))
        return VISE_OK;
    uint64_t ped_lo = 0u, ped_hi = 0u;
    if (!valid_handle_args(ctx, ped_lo, ped_hi))
        return VISE_OK;

    if (state->count_ped_overrides != nullptr) {
        uint32_t live_count = 0u;
        const vise_status_t st = state->count_ped_overrides(
            state->count_ped_overrides_user, ped_lo, ped_hi, &live_count);
        if (st != VISE_OK)
            return VISE_OK;
        if (live_count == 0u) {
            try {
                std::lock_guard<std::mutex> lock(state->pose_mutex);
                erase_ped_from_cache_locked(*state, ped_lo, ped_hi);
            } catch (...) {
            }
        }
        ctx.set_return_i32(static_cast<int32_t>(live_count));
        return VISE_OK;
    }

    try {
        std::lock_guard<std::mutex> lock(state->pose_mutex);
        int32_t count = 0;
        for (const auto& [key, _] : state->pose_channels) {
            if (key.ped_lo == ped_lo && key.ped_hi == ped_hi)
                ++count;
        }
        ctx.set_return_i32(count);
        return VISE_OK;
    } catch (...) {
        return VISE_ERR_INTERNAL;
    }
}

vise_status_t ped_bone_count_native(void* user, NativeCallContext& ctx) noexcept
{
    ctx.set_return_i32(-1);
    auto* const state = static_cast<PoseWeaponNativesState*>(user);
    if (!ready_for_call(state))
        return VISE_ERR_UNAVAILABLE;
    if (!pose_api_ready(*state) || !state->pose_api->bone_count)
        return VISE_OK;
    uint64_t ped_lo = 0u, ped_hi = 0u;
    if (!valid_handle_args(ctx, ped_lo, ped_hi))
        return VISE_OK;

    uint32_t count = 0u;
    const vise_status_t st =
        state->pose_api->bone_count(state->pose_api->base.ctx, ped_lo, ped_hi, &count);
    if (st != VISE_OK)
        return VISE_OK;
    ctx.set_return_i32(static_cast<int32_t>(count));
    return VISE_OK;
}

// ---------------------------------------------------------------------------
// Live 1.0.2.1 weapon catalog & verified CWeaponInfo / CWeaponInfoSpec access
// ---------------------------------------------------------------------------

struct LiveWeaponCatalog {
    uintptr_t db_base = 0u;
    uintptr_t offsets_addr = 0u;
    uint32_t count = 0u;
    uint32_t capacity = 0u;
};

struct LiveWeaponPointers {
    uintptr_t entry = 0u;
    uintptr_t info = 0u;
    uintptr_t spec = 0u;
};

bool read_weapon_catalog(const PoseWeaponNativesState& state, LiveWeaponCatalog& out) noexcept
{
    out = {};
    if (state.db_base_ptr_addr == 0u || state.weapon_catalog_ptr_addr == 0u)
        return false;
    const auto reader = effective_read(state);
    uintptr_t db_base = 0u;
    uintptr_t header_addr = 0u;
    if (!read_val(reader, state.db_base_ptr_addr, db_base) || !canonical_obj(db_base))
        return false;
    if (!read_val(reader, state.weapon_catalog_ptr_addr, header_addr) || !canonical_obj(header_addr))
        return false;

    WeaponCatalogHeader header{};
    if (!read_val(reader, header_addr, header))
        return false;
    if (state.expected_vtable_addr != 0u && header.vtable != state.expected_vtable_addr)
        return false;
    if (state.expected_type_tag != 0u && header.tag != state.expected_type_tag)
        return false;
    if (header.capacity > kMaxWeaponCatalogRows || header.count > header.capacity)
        return false;
    if (header.count > 0u) {
        if ((header.offsets & 3u) != 0u ||
            !range_ok(static_cast<uintptr_t>(header.offsets),
                      static_cast<std::size_t>(header.count) * sizeof(uint32_t))) {
            return false;
        }
    }

    out.db_base = db_base;
    out.offsets_addr = static_cast<uintptr_t>(header.offsets);
    out.count = header.count;
    out.capacity = header.capacity;
    return true;
}

bool read_weapon_entry_at(const PoseWeaponNativesState& state,
                          const LiveWeaponCatalog& cat,
                          uint32_t index,
                          uintptr_t& out_entry,
                          uint32_t& out_hash) noexcept
{
    out_entry = 0u;
    out_hash = 0u;
    if (index >= cat.count)
        return false;
    const auto reader = effective_read(state);
    uint32_t offset = 0u;
    if (!read_val(reader, cat.offsets_addr + static_cast<uintptr_t>(index) * sizeof(uint32_t),
                  offset) ||
        offset == 0u) {
        return false;
    }
    if (static_cast<uintptr_t>(offset) > kMaxValidPtr - cat.db_base)
        return false;
    const uintptr_t entry = cat.db_base + static_cast<uintptr_t>(offset);
    if (!canonical_obj(entry))
        return false;

    uint8_t valid = 0u;
    uint32_t key = 0u;
    if (!read_val(reader, entry + kWeaponEntryValid, valid) || valid == 0u ||
        !read_val(reader, entry + kWeaponEntryKey, key) || key == 0u) {
        return false;
    }
    out_entry = entry;
    out_hash = key;
    return true;
}

bool find_weapon_pointers(const PoseWeaponNativesState& state,
                          uint32_t weapon_hash,
                          LiveWeaponPointers& out) noexcept
{
    out = {};
    if (weapon_hash == 0u)
        return false;
    LiveWeaponCatalog cat{};
    if (!read_weapon_catalog(state, cat))
        return false;

    const auto reader = effective_read(state);
    for (uint32_t i = 0u; i < cat.count; ++i) {
        uintptr_t entry = 0u;
        uint32_t key = 0u;
        if (!read_weapon_entry_at(state, cat, i, entry, key) || key != weapon_hash)
            continue;
        uintptr_t info = 0u;
        uintptr_t spec = 0u;
        if (!read_val(reader, entry + kWeaponEntryInfo, info) || !canonical_obj(info))
            return false;
        if (!read_val(reader, info + kWeaponInfoSpecOffset, spec) || !canonical_obj(spec))
            return false;
        out.entry = entry;
        out.info = info;
        out.spec = spec;
        return true;
    }
    return false;
}

enum class WeaponFieldKind : uint8_t {
    spec_u32 = 0,
    spec_carry_class = 1,
    spec_sublethal_bit = 2,
    info_default_ammo_ro = 3,
    info_ammo_slot_count_ro = 4,
};

struct WeaponFieldDesc {
    uint32_t hash = 0u;
    WeaponFieldKind kind = WeaponFieldKind::spec_u32;
    std::size_t offset = 0u;
    bool writable = false;
};

constexpr std::array<WeaponFieldDesc, 7> kWeaponFields{{
    {weapon_field_group_hash, WeaponFieldKind::spec_u32, kWeaponSpecGroupHashOffset, true},
    {weapon_field_carry_class, WeaponFieldKind::spec_carry_class, kWeaponSpecCarryClassOffset, true},
    {weapon_field_infinite_ammo_flag, WeaponFieldKind::spec_u32, kWeaponSpecInfiniteAmmoFlagOffset, true},
    {weapon_field_weapon_flags, WeaponFieldKind::spec_u32, kWeaponSpecFlags348Offset, true},
    {weapon_field_sublethal, WeaponFieldKind::spec_sublethal_bit, kWeaponSpecSublethalByteOffset, true},
    {weapon_field_default_ammo, WeaponFieldKind::info_default_ammo_ro, kWeaponInfoAmmoSlotsOffset, false},
    {weapon_field_ammo_slot_count, WeaponFieldKind::info_ammo_slot_count_ro,
     kWeaponInfoAmmoSlotCountOffset, false},
}};

const WeaponFieldDesc* find_weapon_field(uint32_t field_hash) noexcept
{
    for (const auto& field : kWeaponFields) {
        if (field.hash == field_hash)
            return &field;
    }
    return nullptr;
}

bool read_weapon_field_value(const PoseWeaponNativesState& state,
                             const LiveWeaponPointers& ptrs,
                             const WeaponFieldDesc& field,
                             uint32_t& out_value) noexcept
{
    out_value = 0u;
    const auto reader = effective_read(state);
    switch (field.kind) {
    case WeaponFieldKind::spec_u32:
    case WeaponFieldKind::spec_carry_class:
        return read_val(reader, ptrs.spec + field.offset, out_value);
    case WeaponFieldKind::spec_sublethal_bit: {
        uint8_t byte_val = 0u;
        if (!read_val(reader, ptrs.spec + field.offset, byte_val))
            return false;
        out_value = (byte_val & kWeaponSpecSublethalBitMask) != 0u ? 1u : 0u;
        return true;
    }
    case WeaponFieldKind::info_ammo_slot_count_ro: {
        uint16_t slot_count = 0u;
        if (!read_val(reader, ptrs.info + field.offset, slot_count))
            return false;
        out_value = static_cast<uint32_t>(slot_count);
        return true;
    }
    case WeaponFieldKind::info_default_ammo_ro: {
        uintptr_t slots = 0u;
        uint16_t slot_count = 0u;
        if (!read_val(reader, ptrs.info + kWeaponInfoAmmoSlotsOffset, slots) ||
            !read_val(reader, ptrs.info + kWeaponInfoAmmoSlotCountOffset, slot_count)) {
            return false;
        }
        if (slot_count == 0u) {
            out_value = 0u;
            return true;
        }
        if (!canonical_obj(slots))
            return false;
        uintptr_t slot0 = 0u;
        if (!read_val(reader, slots, slot0) || !canonical_obj(slot0))
            return false;
        uintptr_t ammo = 0u;
        if (!read_val(reader, slot0 + kWeaponSlotAmmoOffset, ammo))
            return false;
        if (ammo == 0u) {
            out_value = 0u;
            return true;
        }
        if (!canonical_obj(ammo))
            return false;
        return read_val(reader, ammo + kWeaponEntryKey, out_value);
    }
    }
    return false;
}

bool write_weapon_field_value(const PoseWeaponNativesState& state,
                              const LiveWeaponPointers& ptrs,
                              const WeaponFieldDesc& field,
                              uint32_t value) noexcept
{
    if (!field.writable)
        return false;
    const auto reader = effective_read(state);
    const auto writer = effective_write(state);
    switch (field.kind) {
    case WeaponFieldKind::spec_u32:
        return write_val(writer, ptrs.spec + field.offset, value);
    case WeaponFieldKind::spec_carry_class:
        if (value < 1u || value > 3u)
            return false;
        return write_val(writer, ptrs.spec + field.offset, value);
    case WeaponFieldKind::spec_sublethal_bit: {
        if (value > 1u)
            return false;
        uint8_t byte_val = 0u;
        if (!read_val(reader, ptrs.spec + field.offset, byte_val))
            return false;
        if (value != 0u)
            byte_val = static_cast<uint8_t>(byte_val | kWeaponSpecSublethalBitMask);
        else
            byte_val = static_cast<uint8_t>(byte_val & ~kWeaponSpecSublethalBitMask);
        return write_val(writer, ptrs.spec + field.offset, byte_val);
    }
    case WeaponFieldKind::info_default_ammo_ro:
    case WeaponFieldKind::info_ammo_slot_count_ro:
        return false;
    }
    return false;
}

vise_status_t weapon_info_count_native(void* user, NativeCallContext& ctx) noexcept
{
    ctx.set_return_i32(-1);
    auto* const state = static_cast<PoseWeaponNativesState*>(user);
    if (!ready_for_call(state))
        return VISE_ERR_UNAVAILABLE;
    LiveWeaponCatalog cat{};
    if (!read_weapon_catalog(*state, cat))
        return VISE_OK;
    ctx.set_return_i32(static_cast<int32_t>(cat.count));
    return VISE_OK;
}

vise_status_t weapon_info_hash_at_native(void* user, NativeCallContext& ctx) noexcept
{
    ctx.set_return_u64(0u);
    auto* const state = static_cast<PoseWeaponNativesState*>(user);
    if (!ready_for_call(state))
        return VISE_ERR_UNAVAILABLE;
    if (ctx.arg_count < 1u)
        return VISE_OK;
    const int32_t index = ctx.arg_i32(0u);
    if (index < 0)
        return VISE_OK;

    LiveWeaponCatalog cat{};
    if (!read_weapon_catalog(*state, cat))
        return VISE_OK;
    uintptr_t entry = 0u;
    uint32_t key = 0u;
    if (!read_weapon_entry_at(*state, cat, static_cast<uint32_t>(index), entry, key))
        return VISE_OK;
    ctx.set_return_u64(key);
    return VISE_OK;
}

vise_status_t weapon_info_get_u32_native(void* user, NativeCallContext& ctx) noexcept
{
    ctx.set_return_u64(0u, 0u);
    ctx.set_return_u64(0u, 1u);
    auto* const state = static_cast<PoseWeaponNativesState*>(user);
    if (!ready_for_call(state))
        return VISE_ERR_UNAVAILABLE;
    if (ctx.arg_count < 2u)
        return VISE_OK;
    const uint32_t weapon_hash = static_cast<uint32_t>(ctx.args[0]);
    const uint32_t field_hash = static_cast<uint32_t>(ctx.args[1]);
    const WeaponFieldDesc* field = find_weapon_field(field_hash);
    if (!field)
        return VISE_OK;

    LiveWeaponPointers ptrs{};
    if (!find_weapon_pointers(*state, weapon_hash, ptrs))
        return VISE_OK;

    uint32_t value = 0u;
    if (!read_weapon_field_value(*state, ptrs, *field, value))
        return VISE_OK;
    ctx.set_return_u64(1u, 0u);
    ctx.set_return_u64(value, 1u);
    return VISE_OK;
}

vise_status_t weapon_info_set_u32_native(void* user, NativeCallContext& ctx) noexcept
{
    ctx.set_return_u64(0u);
    auto* const state = static_cast<PoseWeaponNativesState*>(user);
    if (!ready_for_call(state))
        return VISE_ERR_UNAVAILABLE;
    if (ctx.arg_count < 3u)
        return VISE_OK;
    const uint32_t weapon_hash = static_cast<uint32_t>(ctx.args[0]);
    const uint32_t field_hash = static_cast<uint32_t>(ctx.args[1]);
    const uint32_t value = static_cast<uint32_t>(ctx.args[2]);
    const WeaponFieldDesc* field = find_weapon_field(field_hash);
    if (!field || !field->writable)
        return VISE_OK;

    LiveWeaponPointers ptrs{};
    if (!find_weapon_pointers(*state, weapon_hash, ptrs))
        return VISE_OK;

    try {
        std::lock_guard<std::mutex> lock(state->weapon_mutex);
        const WeaponFieldBackupKey key{weapon_hash, field_hash};
        uint32_t stock_before = 0u;
        const bool already_recorded = state->weapon_stock.find(key) != state->weapon_stock.end();
        if (!already_recorded && !read_weapon_field_value(*state, ptrs, *field, stock_before))
            return VISE_OK;
        if (!write_weapon_field_value(*state, ptrs, *field, value))
            return VISE_OK;
        if (!already_recorded)
            state->weapon_stock.emplace(key, stock_before);
        ctx.set_return_u64(1u);
        return VISE_OK;
    } catch (...) {
        return VISE_ERR_OUT_OF_MEMORY;
    }
}

vise_status_t weapon_info_reset_native(void* user, NativeCallContext& ctx) noexcept
{
    ctx.set_return_u64(0u);
    auto* const state = static_cast<PoseWeaponNativesState*>(user);
    if (!ready_for_call(state))
        return VISE_ERR_UNAVAILABLE;
    if (ctx.arg_count < 2u)
        return VISE_OK;
    const uint32_t weapon_hash = static_cast<uint32_t>(ctx.args[0]);
    const uint32_t field_hash = static_cast<uint32_t>(ctx.args[1]);
    const WeaponFieldDesc* field = find_weapon_field(field_hash);
    if (!field || !field->writable)
        return VISE_OK;

    try {
        std::lock_guard<std::mutex> lock(state->weapon_mutex);
        const WeaponFieldBackupKey key{weapon_hash, field_hash};
        const auto it = state->weapon_stock.find(key);
        if (it == state->weapon_stock.end())
            return VISE_OK;
        LiveWeaponPointers ptrs{};
        if (!find_weapon_pointers(*state, weapon_hash, ptrs))
            return VISE_OK;
        if (!write_weapon_field_value(*state, ptrs, *field, it->second))
            return VISE_OK;
        state->weapon_stock.erase(it);
        ctx.set_return_u64(1u);
        return VISE_OK;
    } catch (...) {
        return VISE_ERR_INTERNAL;
    }
}

vise_status_t weapon_info_reset_all_native(void* user, NativeCallContext& ctx) noexcept
{
    ctx.set_return_u64(0u);
    auto* const state = static_cast<PoseWeaponNativesState*>(user);
    if (!ready_for_call(state))
        return VISE_ERR_UNAVAILABLE;
    const uint32_t filter_weapon = ctx.arg_count >= 1u ? static_cast<uint32_t>(ctx.args[0]) : 0u;

    try {
        std::lock_guard<std::mutex> lock(state->weapon_mutex);
        std::vector<WeaponFieldBackupKey> matched;
        for (const auto& [key, _] : state->weapon_stock) {
            if (filter_weapon == 0u || key.weapon_hash == filter_weapon)
                matched.push_back(key);
        }
        if (matched.empty())
            return VISE_OK;

        bool all_ok = true;
        for (const auto& key : matched) {
            const WeaponFieldDesc* field = find_weapon_field(key.field_hash);
            LiveWeaponPointers ptrs{};
            if (!field || !find_weapon_pointers(*state, key.weapon_hash, ptrs) ||
                !write_weapon_field_value(*state, ptrs, *field, state->weapon_stock[key])) {
                all_ok = false;
                continue;
            }
            state->weapon_stock.erase(key);
        }
        ctx.set_return_u64(all_ok ? 1u : 0u);
        return VISE_OK;
    } catch (...) {
        return VISE_ERR_OUT_OF_MEMORY;
    }
}

} // namespace

PoseQuat pose_euler_deg_to_quat(float rx_deg, float ry_deg, float rz_deg) noexcept
{
    const float hx = rx_deg * (kDegToRad * 0.5f);
    const float hy = ry_deg * (kDegToRad * 0.5f);
    const float hz = rz_deg * (kDegToRad * 0.5f);

    const float sx = std::sin(hx);
    const float cx = std::cos(hx);
    const float sy = std::sin(hy);
    const float cy = std::cos(hy);
    const float sz = std::sin(hz);
    const float cz = std::cos(hz);

    PoseQuat q;
    q.w = cx * cy * cz + sx * sy * sz;
    q.x = sx * cy * cz - cx * sy * sz;
    q.y = cx * sy * cz + sx * cy * sz;
    q.z = cx * cy * sz - sx * sy * cz;
    return AnimPoseManager::canonicalize(q);
}

bool default_weapon_info_read(uintptr_t addr, void* dst, std::size_t size) noexcept
{
    if (!dst || size == 0u || !range_ok(addr, size))
        return false;
#ifdef _WIN32
    constexpr DWORD kReadMask = PAGE_READONLY | PAGE_READWRITE | PAGE_WRITECOPY |
                                PAGE_EXECUTE_READ | PAGE_EXECUTE_READWRITE |
                                PAGE_EXECUTE_WRITECOPY;
    if (!range_has_protection(addr, size, kReadMask))
        return false;
#endif
    GuardedMemcpyArgs args{dst, reinterpret_cast<const void*>(addr), size};
    return !invoke_guarded(guarded_memcpy_thunk, &args).faulted;
}

bool default_weapon_info_write(uintptr_t addr, const void* src, std::size_t size) noexcept
{
    if (!src || size == 0u || !range_ok(addr, size))
        return false;
#ifdef _WIN32
    constexpr DWORD kWriteMask =
        PAGE_READWRITE | PAGE_WRITECOPY | PAGE_EXECUTE_READWRITE | PAGE_EXECUTE_WRITECOPY;
    if (!range_has_protection(addr, size, kWriteMask))
        return false;
#endif
    GuardedMemcpyArgs args{reinterpret_cast<void*>(addr), src, size};
    return !invoke_guarded(guarded_memcpy_thunk, &args).faulted;
}

void PoseWeaponNativesState::restore_all_weapon_overrides() noexcept
{
    try {
        {
            std::lock_guard<std::mutex> lock(weapon_mutex);
            for (const auto& [key, stock_value] : weapon_stock) {
                const WeaponFieldDesc* field = find_weapon_field(key.field_hash);
                LiveWeaponPointers ptrs{};
                if (field && find_weapon_pointers(*this, key.weapon_hash, ptrs))
                    (void)write_weapon_field_value(*this, ptrs, *field, stock_value);
            }
            weapon_stock.clear();
        }
        {
            std::lock_guard<std::mutex> lock(pose_mutex);
            pose_channels.clear();
        }
    } catch (...) {
    }
}

vise_status_t register_ped_bone_pose_natives(NativeRegistry& registry,
                                             PoseWeaponNativesState& state)
{
    struct Entry {
        uint64_t hash;
        NativeHandler fn;
        const char* name;
    };
    const std::array<Entry, 7> entries{{
        {ped_bone_set_rotation_hash, &ped_bone_set_rotation_native, ped_bone_set_rotation_name},
        {ped_bone_set_offset_hash, &ped_bone_set_offset_native, ped_bone_set_offset_name},
        {ped_bone_set_scale_hash, &ped_bone_set_scale_native, ped_bone_set_scale_name},
        {ped_bone_clear_hash, &ped_bone_clear_native, ped_bone_clear_name},
        {ped_bone_clear_all_hash, &ped_bone_clear_all_native, ped_bone_clear_all_name},
        {ped_bone_override_count_hash, &ped_bone_override_count_native, ped_bone_override_count_name},
        {ped_bone_count_hash, &ped_bone_count_native, ped_bone_count_name},
    }};
    for (const auto& entry : entries) {
        const vise_status_t st = registry.register_native(entry.hash, entry.fn, &state, entry.name);
        if (st != VISE_OK)
            return st;
    }
    return VISE_OK;
}

vise_status_t register_weapon_info_natives(NativeRegistry& registry,
                                           PoseWeaponNativesState& state)
{
    struct Entry {
        uint64_t hash;
        NativeHandler fn;
        const char* name;
    };
    const std::array<Entry, 6> entries{{
        {weapon_info_count_hash, &weapon_info_count_native, weapon_info_count_name},
        {weapon_info_hash_at_hash, &weapon_info_hash_at_native, weapon_info_hash_at_name},
        {weapon_info_get_u32_hash, &weapon_info_get_u32_native, weapon_info_get_u32_name},
        {weapon_info_set_u32_hash, &weapon_info_set_u32_native, weapon_info_set_u32_name},
        {weapon_info_reset_hash, &weapon_info_reset_native, weapon_info_reset_name},
        {weapon_info_reset_all_hash, &weapon_info_reset_all_native, weapon_info_reset_all_name},
    }};
    for (const auto& entry : entries) {
        const vise_status_t st = registry.register_native(entry.hash, entry.fn, &state, entry.name);
        if (st != VISE_OK)
            return st;
    }
    return VISE_OK;
}

vise_status_t register_pose_weapon_natives(NativeRegistry& registry,
                                           PoseWeaponNativesState& state)
{
    const vise_status_t pose_st = register_ped_bone_pose_natives(registry, state);
    if (pose_st != VISE_OK)
        return pose_st;
    return register_weapon_info_natives(registry, state);
}

} // namespace vise::core
