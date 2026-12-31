#include <vise/weapon_tuning.hpp>
#include <vise/fault_guard.hpp>

#include <algorithm>
#include <array>
#include <cmath>
#include <cstring>
#include <limits>
#include <unordered_set>

#ifdef _WIN32
#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#ifndef NOMINMAX
#define NOMINMAX
#endif
#include <windows.h>
#elif defined(PENGVIN_NATIVE)
extern "C" {
bool pengvin_vise_memory_readable(std::uintptr_t at, std::size_t size) noexcept;
bool pengvin_vise_memory_writable(std::uintptr_t at, std::size_t size) noexcept;
}
#endif

namespace vise::core {
namespace {

constexpr uintptr_t kMinValidPtr = 0x10000u;
#ifdef _WIN32
constexpr uintptr_t kMaxValidPtr = 0x00007FFFFFFEFFFFull;
#else
constexpr uintptr_t kMaxValidPtr = 0x00FFFFFFFFFFFFFFull;
#endif

struct GuardedCopyArgs {
    void* dst = nullptr;
    const void* src = nullptr;
    std::size_t size = 0u;
};

void guarded_copy_thunk(void* user)
{
    auto& args = *static_cast<GuardedCopyArgs*>(user);
    std::memcpy(args.dst, args.src, args.size);
}

[[nodiscard]] bool range_ok(uintptr_t addr, std::size_t size) noexcept
{
    if (size == 0u || addr < kMinValidPtr || addr > kMaxValidPtr)
        return false;
    return size - 1u <= kMaxValidPtr - addr;
}

[[nodiscard]] bool canonical_aligned(uintptr_t addr, std::size_t alignment) noexcept
{
    return range_ok(addr, alignment) && (addr & (alignment - 1u)) == 0u;
}

#ifdef _WIN32
[[nodiscard]] bool range_has_protection(
    uintptr_t addr, std::size_t size, DWORD required_mask) noexcept
{
    if (!range_ok(addr, size))
        return false;
    uintptr_t cursor = addr;
    const uintptr_t end = addr + size;
    while (cursor < end) {
        MEMORY_BASIC_INFORMATION mbi{};
        if (!::VirtualQuery(reinterpret_cast<const void*>(cursor), &mbi, sizeof(mbi)))
            return false;
        if (mbi.State != MEM_COMMIT ||
            (mbi.Protect & (PAGE_GUARD | PAGE_NOACCESS)) != 0u ||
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

[[nodiscard]] bool ascii_iequals(std::string_view a, std::string_view b) noexcept
{
    if (a.size() != b.size())
        return false;
    for (std::size_t i = 0u; i < a.size(); ++i) {
        unsigned char ca = static_cast<unsigned char>(a[i]);
        unsigned char cb = static_cast<unsigned char>(b[i]);
        if (ca >= static_cast<unsigned char>('A') && ca <= static_cast<unsigned char>('Z'))
            ca = static_cast<unsigned char>(ca - static_cast<unsigned char>('A') +
                                            static_cast<unsigned char>('a'));
        if (cb >= static_cast<unsigned char>('A') && cb <= static_cast<unsigned char>('Z'))
            cb = static_cast<unsigned char>(cb - static_cast<unsigned char>('A') +
                                            static_cast<unsigned char>('a'));
        if (ca != cb)
            return false;
    }
    return true;
}

// Binary-verified VI 1.0.2.1 weapon ballistics & tuning field table.
// Every offset is directly verified against game_scarlett_master.exe (1.0.2.1).
constexpr std::array<WeaponTuningFieldDescriptor, VISE_WEAPON_FIELD_COUNT> kFieldDescriptors = {{
    {
        VISE_WEAPON_FIELD_DAMAGE,
        "damage",
        VISE_WEAPON_TUNING_TARGET_AMMO_SPEC,
        kWeaponTuningAmmoSpecDamageOffset,
        VISE_WEAPON_TUNING_SCALAR_F32,
        0.0,
        100000.0,
        VISE_WEAPON_TUNING_DESC_FLAG_OPTIONAL_SUBSTRUCT
    },
    {
        VISE_WEAPON_FIELD_DAMAGE_FALLOFF_RANGE_SCALE,
        "damage_falloff_range_scale",
        VISE_WEAPON_TUNING_TARGET_WEAPON_INFO,
        kWeaponTuningInfoFallOffRangeScaleOffset,
        VISE_WEAPON_TUNING_SCALAR_F32,
        0.01,
        100.0,
        VISE_WEAPON_TUNING_DESC_FLAG_NONE
    },
    {
        VISE_WEAPON_FIELD_CLIP_SIZE,
        "clip_size",
        VISE_WEAPON_TUNING_TARGET_CLIP_ENTRY,
        kWeaponTuningClipEntrySizeOffset,
        VISE_WEAPON_TUNING_SCALAR_I32,
        0.0,
        10000.0,
        VISE_WEAPON_TUNING_DESC_FLAG_OPTIONAL_SUBSTRUCT
    },
    {
        VISE_WEAPON_FIELD_BULLETS_IN_BATCH,
        "bullets_in_batch",
        VISE_WEAPON_TUNING_TARGET_AMMO_BALLISTICS_SPEC,
        kWeaponTuningBallisticsBulletsInBatchOffset,
        VISE_WEAPON_TUNING_SCALAR_U32,
        1.0,
        64.0,
        VISE_WEAPON_TUNING_DESC_FLAG_OPTIONAL_SUBSTRUCT
    },
    {
        VISE_WEAPON_FIELD_MAX_PENETRATIONS,
        "max_penetrations",
        VISE_WEAPON_TUNING_TARGET_AMMO_BALLISTICS_SPEC,
        kWeaponTuningBallisticsMaxPenetrationsOffset,
        VISE_WEAPON_TUNING_SCALAR_U32,
        0.0,
        32.0,
        VISE_WEAPON_TUNING_DESC_FLAG_OPTIONAL_SUBSTRUCT
    },
    {
        VISE_WEAPON_FIELD_BATCH_SPREAD,
        "batch_spread",
        VISE_WEAPON_TUNING_TARGET_WEAPON_SPEC,
        kWeaponTuningSpecBatchSpreadOffset,
        VISE_WEAPON_TUNING_SCALAR_F32,
        0.0,
        45.0,
        VISE_WEAPON_TUNING_DESC_FLAG_NONE
    },
    {
        VISE_WEAPON_FIELD_TIME_BETWEEN_SHOTS,
        "time_between_shots",
        VISE_WEAPON_TUNING_TARGET_WEAPON_SPEC,
        kWeaponTuningSpecTimeBetweenShotsOffset,
        VISE_WEAPON_TUNING_SCALAR_F32,
        0.0,
        30.0,
        VISE_WEAPON_TUNING_DESC_FLAG_NONE
    },
    {
        VISE_WEAPON_FIELD_COOLDOWN_TIME,
        "cooldown_time",
        VISE_WEAPON_TUNING_TARGET_WEAPON_SPEC,
        kWeaponTuningSpecCooldownTimeOffset,
        VISE_WEAPON_TUNING_SCALAR_F32,
        0.0,
        30.0,
        VISE_WEAPON_TUNING_DESC_FLAG_NONE
    },
    {
        VISE_WEAPON_FIELD_LOCK_ON_RANGE,
        "lock_on_range",
        VISE_WEAPON_TUNING_TARGET_RANGE_BLOCK,
        kWeaponTuningRangeLockOnOffset,
        VISE_WEAPON_TUNING_SCALAR_F32,
        0.0,
        5000.0,
        VISE_WEAPON_TUNING_DESC_FLAG_NONE
    },
    {
        VISE_WEAPON_FIELD_LOCK_ON_RANGE_IN_VEHICLE,
        "lock_on_range_in_vehicle",
        VISE_WEAPON_TUNING_TARGET_RANGE_BLOCK,
        kWeaponTuningRangeLockOnInVehicleOffset,
        VISE_WEAPON_TUNING_SCALAR_F32,
        0.0,
        5000.0,
        VISE_WEAPON_TUNING_DESC_FLAG_NONE
    },
    {
        VISE_WEAPON_FIELD_WEAPON_RANGE,
        "weapon_range",
        VISE_WEAPON_TUNING_TARGET_RANGE_BLOCK,
        kWeaponTuningRangeWeaponOffset,
        VISE_WEAPON_TUNING_SCALAR_F32,
        0.0,
        10000.0,
        VISE_WEAPON_TUNING_DESC_FLAG_NONE
    },
    {
        VISE_WEAPON_FIELD_VEHICLE_WEAPON_RANGE,
        "vehicle_weapon_range",
        VISE_WEAPON_TUNING_TARGET_RANGE_BLOCK,
        kWeaponTuningRangeVehicleWeaponOffset,
        VISE_WEAPON_TUNING_SCALAR_F32,
        0.0,
        10000.0,
        VISE_WEAPON_TUNING_DESC_FLAG_NONE
    },
    {
        VISE_WEAPON_FIELD_ACCURACY_SPREAD,
        "accuracy_spread",
        VISE_WEAPON_TUNING_TARGET_ACCURACY_INFO,
        kWeaponTuningAccuracySpreadOffset,
        VISE_WEAPON_TUNING_SCALAR_F32,
        0.0,
        90.0,
        VISE_WEAPON_TUNING_DESC_FLAG_OPTIONAL_SUBSTRUCT
    },
    {
        VISE_WEAPON_FIELD_RUN_AND_GUN_ACCURACY_MODIFIER,
        "run_and_gun_accuracy_modifier",
        VISE_WEAPON_TUNING_TARGET_ACCURACY_INFO,
        kWeaponTuningAccuracyRunAndGunOffset,
        VISE_WEAPON_TUNING_SCALAR_F32,
        0.0,
        20.0,
        VISE_WEAPON_TUNING_DESC_FLAG_OPTIONAL_SUBSTRUCT
    },
    {
        VISE_WEAPON_FIELD_ACCURACY_FALLOFF_RANGE_START,
        "accuracy_falloff_range_start",
        VISE_WEAPON_TUNING_TARGET_ACCURACY_INFO,
        kWeaponTuningAccuracyFallOffStartOffset,
        VISE_WEAPON_TUNING_SCALAR_F32,
        0.0,
        5000.0,
        VISE_WEAPON_TUNING_DESC_FLAG_OPTIONAL_SUBSTRUCT
    },
    {
        VISE_WEAPON_FIELD_ACCURACY_FALLOFF_RANGE_END,
        "accuracy_falloff_range_end",
        VISE_WEAPON_TUNING_TARGET_ACCURACY_INFO,
        kWeaponTuningAccuracyFallOffEndOffset,
        VISE_WEAPON_TUNING_SCALAR_F32,
        0.0,
        5000.0,
        VISE_WEAPON_TUNING_DESC_FLAG_OPTIONAL_SUBSTRUCT
    },
    {
        VISE_WEAPON_FIELD_ACCURACY_FALLOFF_MIN,
        "accuracy_falloff_min",
        VISE_WEAPON_TUNING_TARGET_ACCURACY_INFO,
        kWeaponTuningAccuracyFallOffMinOffset,
        VISE_WEAPON_TUNING_SCALAR_F32,
        0.0,
        10.0,
        VISE_WEAPON_TUNING_DESC_FLAG_OPTIONAL_SUBSTRUCT
    },
    {
        VISE_WEAPON_FIELD_RECOIL_ACCURACY_MIN,
        "recoil_accuracy_min",
        VISE_WEAPON_TUNING_TARGET_ACCURACY_INFO,
        kWeaponTuningAccuracyRecoilMinOffset,
        VISE_WEAPON_TUNING_SCALAR_F32,
        0.0,
        90.0,
        VISE_WEAPON_TUNING_DESC_FLAG_OPTIONAL_SUBSTRUCT
    },
    {
        VISE_WEAPON_FIELD_RECOIL_ACCURACY_MAX,
        "recoil_accuracy_max",
        VISE_WEAPON_TUNING_TARGET_ACCURACY_INFO,
        kWeaponTuningAccuracyRecoilMaxOffset,
        VISE_WEAPON_TUNING_SCALAR_F32,
        0.0,
        90.0,
        VISE_WEAPON_TUNING_DESC_FLAG_OPTIONAL_SUBSTRUCT
    },
    {
        VISE_WEAPON_FIELD_RECOIL_ERROR_TIME,
        "recoil_error_time",
        VISE_WEAPON_TUNING_TARGET_ACCURACY_INFO,
        kWeaponTuningAccuracyRecoilErrorTimeOffset,
        VISE_WEAPON_TUNING_SCALAR_F32,
        0.0,
        60.0,
        VISE_WEAPON_TUNING_DESC_FLAG_OPTIONAL_SUBSTRUCT
    },
    {
        VISE_WEAPON_FIELD_RECOIL_RECOVERY_RATE,
        "recoil_recovery_rate",
        VISE_WEAPON_TUNING_TARGET_ACCURACY_INFO,
        kWeaponTuningAccuracyRecoilRecoveryRateOffset,
        VISE_WEAPON_TUNING_SCALAR_F32,
        0.0,
        100.0,
        VISE_WEAPON_TUNING_DESC_FLAG_OPTIONAL_SUBSTRUCT
    },
    {
        VISE_WEAPON_FIELD_RECOIL_ACCURACY_HEADSHOT_AI,
        "recoil_accuracy_headshot_ai",
        VISE_WEAPON_TUNING_TARGET_ACCURACY_INFO,
        kWeaponTuningAccuracyHeadshotAiOffset,
        VISE_WEAPON_TUNING_SCALAR_F32,
        0.0,
        100.0,
        VISE_WEAPON_TUNING_DESC_FLAG_OPTIONAL_SUBSTRUCT
    },
    {
        VISE_WEAPON_FIELD_RECOIL_ACCURACY_HEADSHOT_PLAYER,
        "recoil_accuracy_headshot_player",
        VISE_WEAPON_TUNING_TARGET_ACCURACY_INFO,
        kWeaponTuningAccuracyHeadshotPlayerOffset,
        VISE_WEAPON_TUNING_SCALAR_F32,
        0.0,
        100.0,
        VISE_WEAPON_TUNING_DESC_FLAG_OPTIONAL_SUBSTRUCT
    },
    {
        VISE_WEAPON_FIELD_FORCE,
        "force",
        VISE_WEAPON_TUNING_TARGET_FORCE_BLOCK,
        kWeaponTuningForceBaseOffset,
        VISE_WEAPON_TUNING_SCALAR_F32,
        0.0,
        100000.0,
        VISE_WEAPON_TUNING_DESC_FLAG_NONE
    },
    {
        VISE_WEAPON_FIELD_FORCE_FALLOFF_RANGE_START,
        "force_falloff_range_start",
        VISE_WEAPON_TUNING_TARGET_FORCE_BLOCK,
        kWeaponTuningForceFallOffRangeStartOffset,
        VISE_WEAPON_TUNING_SCALAR_F32,
        0.0,
        5000.0,
        VISE_WEAPON_TUNING_DESC_FLAG_NONE
    },
    {
        VISE_WEAPON_FIELD_FORCE_FALLOFF_RANGE_END,
        "force_falloff_range_end",
        VISE_WEAPON_TUNING_TARGET_FORCE_BLOCK,
        kWeaponTuningForceFallOffRangeEndOffset,
        VISE_WEAPON_TUNING_SCALAR_F32,
        0.0,
        5000.0,
        VISE_WEAPON_TUNING_DESC_FLAG_NONE
    },
    {
        VISE_WEAPON_FIELD_FORCE_FALLOFF_MIN,
        "force_falloff_min",
        VISE_WEAPON_TUNING_TARGET_FORCE_BLOCK,
        kWeaponTuningForceFallOffMinOffset,
        VISE_WEAPON_TUNING_SCALAR_F32,
        0.0,
        1.0,
        VISE_WEAPON_TUNING_DESC_FLAG_NONE
    },
    {
        VISE_WEAPON_FIELD_FORCE_MAX_STRENGTH_MULT,
        "force_max_strength_mult",
        VISE_WEAPON_TUNING_TARGET_FORCE_BLOCK,
        kWeaponTuningForceMaxStrengthMultOffset,
        VISE_WEAPON_TUNING_SCALAR_F32,
        0.0,
        10000.0,
        VISE_WEAPON_TUNING_DESC_FLAG_NONE
    },
    {
        VISE_WEAPON_FIELD_AMMO_FORCE_MODIFIER,
        "ammo_force_modifier",
        VISE_WEAPON_TUNING_TARGET_AMMO_SPEC,
        kWeaponTuningAmmoSpecForceModifierOffset,
        VISE_WEAPON_TUNING_SCALAR_F32,
        -1.0,
        100.0,
        VISE_WEAPON_TUNING_DESC_FLAG_OPTIONAL_SUBSTRUCT
    },
    {
        VISE_WEAPON_FIELD_BALLISTICS_FORCE_MODIFIER,
        "ballistics_force_modifier",
        VISE_WEAPON_TUNING_TARGET_AMMO_BALLISTICS_SPEC,
        kWeaponTuningBallisticsForceModifierOffset,
        VISE_WEAPON_TUNING_SCALAR_F32,
        0.0,
        100.0,
        VISE_WEAPON_TUNING_DESC_FLAG_OPTIONAL_SUBSTRUCT
    },
    {
        VISE_WEAPON_FIELD_VEHICLE_IMPACT_FORCE,
        "vehicle_impact_force",
        VISE_WEAPON_TUNING_TARGET_WEAPON_SPEC,
        kWeaponTuningSpecVehicleImpactForceOffset,
        VISE_WEAPON_TUNING_SCALAR_F32,
        0.0,
        100000.0,
        VISE_WEAPON_TUNING_DESC_FLAG_NONE
    },
    {
        VISE_WEAPON_FIELD_FIRE_TYPE,
        "fire_type",
        VISE_WEAPON_TUNING_TARGET_AMMO_SPEC,
        kWeaponTuningAmmoSpecFireTypeOffset,
        VISE_WEAPON_TUNING_SCALAR_U32,
        0.0,
        4.0,
        VISE_WEAPON_TUNING_DESC_FLAG_OPTIONAL_SUBSTRUCT
    },
    {
        VISE_WEAPON_FIELD_WEAPON_FLAGS,
        "weapon_flags",
        VISE_WEAPON_TUNING_TARGET_WEAPON_SPEC,
        kWeaponTuningSpecWeaponFlagsOffset,
        VISE_WEAPON_TUNING_SCALAR_U32,
        0.0,
        4294967295.0,
        VISE_WEAPON_TUNING_DESC_FLAG_BITMASK
    },
}};

struct FieldNameAlias {
    const char* alias;
    vise_weapon_tuning_field_id_t id;
};

constexpr std::array<FieldNameAlias, 11> kFieldAliases = {{
    {"range", VISE_WEAPON_FIELD_WEAPON_RANGE},
    {"spread", VISE_WEAPON_FIELD_ACCURACY_SPREAD},
    {"pellets", VISE_WEAPON_FIELD_BULLETS_IN_BATCH},
    {"penetration", VISE_WEAPON_FIELD_MAX_PENETRATIONS},
    {"fire_delay", VISE_WEAPON_FIELD_TIME_BETWEEN_SHOTS},
    {"impulse", VISE_WEAPON_FIELD_FORCE},
    {"recoil_accuracy_to_allow_headshot_ai", VISE_WEAPON_FIELD_RECOIL_ACCURACY_HEADSHOT_AI},
    {"recoil_accuracy_to_allow_headshot_player", VISE_WEAPON_FIELD_RECOIL_ACCURACY_HEADSHOT_PLAYER},
    {"AccuracySpread", VISE_WEAPON_FIELD_ACCURACY_SPREAD},
    {"LockOnRange", VISE_WEAPON_FIELD_LOCK_ON_RANGE},
    {"BatchSpread", VISE_WEAPON_FIELD_BATCH_SPREAD},
}};

void fill_c_desc(
    const WeaponTuningFieldDescriptor& src,
    vise_weapon_tuning_field_desc_v1& dst) noexcept
{
    const uint32_t out_size = static_cast<uint32_t>(sizeof(vise_weapon_tuning_field_desc_v1));
    std::memset(&dst, 0, sizeof(dst));
    dst.size = out_size;
    dst.field_id = static_cast<uint32_t>(src.id);
    dst.scalar_type = static_cast<uint32_t>(src.scalar_type);
    dst.target_block = static_cast<uint32_t>(src.target);
    dst.byte_offset = static_cast<uint32_t>(src.byte_offset);
    dst.flags = src.flags;
    dst.min_value = src.min_value;
    dst.max_value = src.max_value;
    const std::size_t n = std::strlen(src.name);
    const std::size_t copy_len =
        std::min<std::size_t>(n, VISE_WEAPON_TUNING_FIELD_NAME_MAX - 1u);
    std::memcpy(dst.name, src.name, copy_len);
    dst.name[copy_len] = '\0';
}

void bits_to_value(
    vise_weapon_tuning_scalar_type_t scalar_type,
    uint32_t raw_bits,
    vise_weapon_tuning_value_v1& out) noexcept
{
    std::memset(&out, 0, sizeof(out));
    out.size = static_cast<uint32_t>(sizeof(out));
    out.scalar_type = static_cast<uint32_t>(scalar_type);
    switch (scalar_type) {
    case VISE_WEAPON_TUNING_SCALAR_F32: {
        float f = 0.0f;
        std::memcpy(&f, &raw_bits, sizeof(f));
        out.f32_value = f;
        break;
    }
    case VISE_WEAPON_TUNING_SCALAR_U32:
        out.u32_value = raw_bits;
        break;
    case VISE_WEAPON_TUNING_SCALAR_I32: {
        int32_t v = 0;
        std::memcpy(&v, &raw_bits, sizeof(v));
        out.i32_value = v;
        break;
    }
    default:
        break;
    }
}

[[nodiscard]] vise_status_t validate_and_encode_value(
    const WeaponTuningFieldDescriptor& desc,
    const vise_weapon_tuning_value_v1& value,
    uint32_t flags,
    uint32_t& out_bits) noexcept
{
    if (value.size < sizeof(vise_weapon_tuning_value_v1))
        return VISE_ERR_INVALID_ARG;
    if (value.scalar_type != static_cast<uint32_t>(desc.scalar_type))
        return VISE_ERR_INVALID_ARG;
    if ((flags & ~VISE_WEAPON_TUNING_SET_CLAMP) != 0u)
        return VISE_ERR_INVALID_ARG;

    const bool clamp = (flags & VISE_WEAPON_TUNING_SET_CLAMP) != 0u;

    switch (desc.scalar_type) {
    case VISE_WEAPON_TUNING_SCALAR_F32: {
        float f = value.f32_value;
        if (!std::isfinite(f))
            return VISE_ERR_INVALID_ARG;
        const double d = static_cast<double>(f);
        if (d < desc.min_value || d > desc.max_value) {
            if (!clamp)
                return VISE_ERR_INVALID_ARG;
            const double clamped = std::clamp(d, desc.min_value, desc.max_value);
            f = static_cast<float>(clamped);
        }
        std::memcpy(&out_bits, &f, sizeof(out_bits));
        return VISE_OK;
    }
    case VISE_WEAPON_TUNING_SCALAR_U32: {
        uint32_t v = value.u32_value;
        const double d = static_cast<double>(v);
        if (d < desc.min_value || d > desc.max_value) {
            if (!clamp)
                return VISE_ERR_INVALID_ARG;
            const double clamped = std::clamp(d, desc.min_value, desc.max_value);
            v = static_cast<uint32_t>(clamped);
        }
        out_bits = v;
        return VISE_OK;
    }
    case VISE_WEAPON_TUNING_SCALAR_I32: {
        int32_t v = value.i32_value;
        const double d = static_cast<double>(v);
        if (d < desc.min_value || d > desc.max_value) {
            if (!clamp)
                return VISE_ERR_INVALID_ARG;
            const double clamped = std::clamp(d, desc.min_value, desc.max_value);
            v = static_cast<int32_t>(clamped);
        }
        std::memcpy(&out_bits, &v, sizeof(out_bits));
        return VISE_OK;
    }
    default:
        return VISE_ERR_INVALID_ARG;
    }
}

} // namespace

bool default_weapon_tuning_read(
    void* /*user*/, uintptr_t addr, void* dst, std::size_t size) noexcept
{
    if (!dst || !range_ok(addr, size))
        return false;
#ifdef _WIN32
    constexpr DWORD kReadableMask =
        PAGE_READONLY | PAGE_READWRITE | PAGE_WRITECOPY |
        PAGE_EXECUTE_READ | PAGE_EXECUTE_READWRITE | PAGE_EXECUTE_WRITECOPY;
    if (!range_has_protection(addr, size, kReadableMask))
        return false;
#elif defined(PENGVIN_NATIVE)
    if (!pengvin_vise_memory_readable(addr, size))
        return false;
#endif
    GuardedCopyArgs args{dst, reinterpret_cast<const void*>(addr), size};
    const FaultReport report = invoke_guarded(&guarded_copy_thunk, &args);
    return !report.faulted;
}

bool default_weapon_tuning_write(
    void* /*user*/, uintptr_t addr, const void* src, std::size_t size) noexcept
{
    if (!src || !range_ok(addr, size))
        return false;
#ifdef _WIN32
    constexpr DWORD kWritableMask =
        PAGE_READWRITE | PAGE_WRITECOPY |
        PAGE_EXECUTE_READWRITE | PAGE_EXECUTE_WRITECOPY;
    if (!range_has_protection(addr, size, kWritableMask))
        return false;
#elif defined(PENGVIN_NATIVE)
    if (!pengvin_vise_memory_writable(addr, size))
        return false;
#endif
    GuardedCopyArgs args{reinterpret_cast<void*>(addr), src, size};
    const FaultReport report = invoke_guarded(&guarded_copy_thunk, &args);
    return !report.faulted;
}

const WeaponTuningFieldDescriptor* weapon_tuning_field_table(
    std::size_t& out_count) noexcept
{
    out_count = kFieldDescriptors.size();
    return kFieldDescriptors.data();
}

const WeaponTuningFieldDescriptor* weapon_tuning_find_field(
    vise_weapon_tuning_field_id_t id) noexcept
{
    const uint32_t raw = static_cast<uint32_t>(id);
    if (raw == 0u || raw > kFieldDescriptors.size())
        return nullptr;
    const auto& desc = kFieldDescriptors[raw - 1u];
    return desc.id == id ? &desc : nullptr;
}

const WeaponTuningFieldDescriptor* weapon_tuning_find_field_by_name(
    std::string_view name) noexcept
{
    if (name.empty())
        return nullptr;
    for (const auto& desc : kFieldDescriptors) {
        if (ascii_iequals(name, desc.name))
            return &desc;
    }
    for (const auto& alias : kFieldAliases) {
        if (ascii_iequals(name, alias.alias))
            return weapon_tuning_find_field(alias.id);
    }
    return nullptr;
}

WeaponTuningManager::WeaponTuningManager() noexcept
{
    init_api_table();
}

WeaponTuningManager::~WeaponTuningManager() noexcept
{
    shutdown();
}

void WeaponTuningManager::init_api_table() noexcept
{
    api_.size = static_cast<uint32_t>(sizeof(vise_weapon_tuning_api_v1));
    api_.version = VISE_WEAPON_TUNING_API_VERSION;
    api_.ctx = this;
    api_.is_available = &WeaponTuningManager::api_is_available;
    api_.list_fields = &WeaponTuningManager::api_list_fields;
    api_.find_field = &WeaponTuningManager::api_find_field;
    api_.list_weapons = &WeaponTuningManager::api_list_weapons;
    api_.get_field = &WeaponTuningManager::api_get_field;
    api_.get_original_field = &WeaponTuningManager::api_get_original_field;
    api_.set_field = &WeaponTuningManager::api_set_field;
    api_.reset_field = &WeaponTuningManager::api_reset_field;
    api_.clear_owner = &WeaponTuningManager::api_clear_owner;
    api_.reset_all = &WeaponTuningManager::api_reset_all;
    api_.stats = &WeaponTuningManager::api_stats;
}

vise_status_t WeaponTuningManager::attach_game_image(
    uintptr_t image_base,
    std::size_t image_size,
    uint32_t coff_timestamp,
    WeaponTuningMemoryOps ops) noexcept
{
    if (image_base < kMinValidPtr)
        return VISE_ERR_INVALID_ARG;
    if (image_size < kWeaponTuningDbBaseRva + sizeof(uintptr_t))
        return VISE_ERR_ABI_MISMATCH;
    if (coff_timestamp != 0u && coff_timestamp != kWeaponTuningExpectedTimestamp)
        return VISE_ERR_ABI_MISMATCH;
    if (image_base > std::numeric_limits<uintptr_t>::max() - image_size)
        return VISE_ERR_INVALID_ARG;

    std::lock_guard<std::mutex> lock(mutex_);
    if (attached_)
        (void)reset_all_locked();

    catalog_ptr_addr_ = image_base + kWeaponTuningCatalogRva;
    db_base_ptr_addr_ = image_base + kWeaponTuningDbBaseRva;
    expected_vtable_ = image_base + kWeaponTuningCatalogVtableRva;
    ops_ = ops;
    attached_ = true;
    weapons_discovered_.store(0u, std::memory_order_relaxed);
    return VISE_OK;
}

vise_status_t WeaponTuningManager::attach_synthetic_catalog(
    uintptr_t catalog_ptr_addr,
    uintptr_t db_base_ptr_addr,
    uintptr_t expected_vtable,
    WeaponTuningMemoryOps ops) noexcept
{
    if (!canonical_aligned(catalog_ptr_addr, sizeof(uintptr_t)) ||
        !canonical_aligned(db_base_ptr_addr, sizeof(uintptr_t))) {
        return VISE_ERR_INVALID_ARG;
    }

    std::lock_guard<std::mutex> lock(mutex_);
    if (attached_)
        (void)reset_all_locked();

    catalog_ptr_addr_ = catalog_ptr_addr;
    db_base_ptr_addr_ = db_base_ptr_addr;
    expected_vtable_ = expected_vtable;
    ops_ = ops;
    attached_ = true;
    weapons_discovered_.store(0u, std::memory_order_relaxed);
    return VISE_OK;
}

void WeaponTuningManager::shutdown() noexcept
{
    std::lock_guard<std::mutex> lock(mutex_);
    if (attached_)
        (void)reset_all_locked();
    attached_ = false;
    catalog_ptr_addr_ = 0u;
    db_base_ptr_addr_ = 0u;
    expected_vtable_ = 0u;
    ops_ = {};
    ledger_.clear();
    weapons_discovered_.store(0u, std::memory_order_relaxed);
}

bool WeaponTuningManager::is_available() const noexcept
{
    std::lock_guard<std::mutex> lock(mutex_);
    if (!attached_)
        return false;
    CatalogSnapshot snap{};
    return read_catalog_locked(snap);
}

bool WeaponTuningManager::read_bytes_locked(
    uintptr_t addr, void* dst, std::size_t size) const noexcept
{
    const WeaponTuningReadFn fn = ops_.read ? ops_.read : &default_weapon_tuning_read;
    const bool ok = fn(ops_.user, addr, dst, size);
    if (!ok)
        faults_.fetch_add(1u, std::memory_order_relaxed);
    return ok;
}

bool WeaponTuningManager::write_bytes_locked(
    uintptr_t addr, const void* src, std::size_t size) const noexcept
{
    const WeaponTuningWriteFn fn = ops_.write ? ops_.write : &default_weapon_tuning_write;
    const bool ok = fn(ops_.user, addr, src, size);
    if (!ok)
        faults_.fetch_add(1u, std::memory_order_relaxed);
    return ok;
}

bool WeaponTuningManager::read_catalog_locked(CatalogSnapshot& out) const noexcept
{
    out = {};
    if (!attached_)
        return false;

    uintptr_t header_addr = 0u;
    uintptr_t db_base = 0u;
    if (!read_bytes_locked(catalog_ptr_addr_, &header_addr, sizeof(header_addr)) ||
        !read_bytes_locked(db_base_ptr_addr_, &db_base, sizeof(db_base))) {
        return false;
    }
    if (!canonical_aligned(header_addr, sizeof(uintptr_t)) ||
        !canonical_aligned(db_base, sizeof(uintptr_t))) {
        return false;
    }

    uintptr_t vtable = 0u;
    uint32_t tag = 0u;
    uint32_t capacity = 0u;
    uint32_t count = 0u;
    uintptr_t offsets_ptr = 0u;

    if (!read_bytes_locked(header_addr + kWeaponTuningCatalogVtableOffset, &vtable, sizeof(vtable)) ||
        !read_bytes_locked(header_addr + kWeaponTuningCatalogTagOffset, &tag, sizeof(tag)) ||
        !read_bytes_locked(header_addr + kWeaponTuningCatalogCapacityOffset, &capacity, sizeof(capacity)) ||
        !read_bytes_locked(header_addr + kWeaponTuningCatalogCountOffset, &count, sizeof(count)) ||
        !read_bytes_locked(header_addr + kWeaponTuningCatalogOffsetsPtrOffset, &offsets_ptr, sizeof(offsets_ptr))) {
        return false;
    }

    if (expected_vtable_ != 0u && vtable != expected_vtable_)
        return false;
    if (tag != kWeaponTuningCatalogTypeTag)
        return false;
    if (capacity > kWeaponTuningMaxCatalogRows || count > capacity)
        return false;
    if (count > 0u && !canonical_aligned(offsets_ptr, sizeof(uint32_t)))
        return false;

    out.header_addr = header_addr;
    out.db_base = db_base;
    out.offsets_ptr = offsets_ptr;
    out.capacity = capacity;
    out.count = count;
    return true;
}

bool WeaponTuningManager::find_weapon_info_locked(
    uint32_t weapon_hash, uintptr_t& out_info) const noexcept
{
    out_info = 0u;
    if (weapon_hash == 0u)
        return false;

    CatalogSnapshot snap{};
    if (!read_catalog_locked(snap) || snap.count == 0u)
        return false;

    std::vector<uint32_t> offsets(snap.count);
    const std::size_t offsets_bytes = static_cast<std::size_t>(snap.count) * sizeof(uint32_t);
    if (!read_bytes_locked(snap.offsets_ptr, offsets.data(), offsets_bytes))
        return false;

    for (uint32_t i = 0u; i < snap.count; ++i) {
        const uint32_t rel = offsets[i];
        if (rel == 0u)
            continue;
        if (rel > kMaxValidPtr - snap.db_base)
            continue;
        const uintptr_t entry_addr = snap.db_base + static_cast<uintptr_t>(rel);
        if (!canonical_aligned(entry_addr, sizeof(uintptr_t)))
            continue;

        uint8_t valid = 0u;
        uint32_t key = 0u;
        uintptr_t info_ptr = 0u;
        if (!read_bytes_locked(entry_addr + kWeaponTuningEntryValidOffset, &valid, sizeof(valid)) ||
            !read_bytes_locked(entry_addr + kWeaponTuningEntryKeyOffset, &key, sizeof(key))) {
            continue;
        }
        if (valid == 0u || key != weapon_hash)
            continue;
        if (!read_bytes_locked(entry_addr + kWeaponTuningEntryInfoPtrOffset, &info_ptr, sizeof(info_ptr)))
            return false;
        if (!canonical_aligned(info_ptr, sizeof(uintptr_t)))
            return false;

        out_info = info_ptr;
        return true;
    }

    return false;
}

vise_status_t WeaponTuningManager::resolve_field_addr_locked(
    uint32_t weapon_hash,
    const WeaponTuningFieldDescriptor& desc,
    uintptr_t& out_addr) const noexcept
{
    out_addr = 0u;
    if (!attached_)
        return VISE_ERR_UNAVAILABLE;

    CatalogSnapshot snap{};
    if (!read_catalog_locked(snap))
        return VISE_ERR_UNAVAILABLE;

    uintptr_t info_ptr = 0u;
    if (!find_weapon_info_locked(weapon_hash, info_ptr))
        return VISE_ERR_NOT_FOUND;

    auto read_ptr = [this](uintptr_t ptr_addr, uintptr_t& dst) noexcept -> bool {
        dst = 0u;
        return read_bytes_locked(ptr_addr, &dst, sizeof(dst));
    };

    auto resolve_ammo_slot0 = [&](uintptr_t& out_slot0) noexcept -> vise_status_t {
        out_slot0 = 0u;
        uint16_t slot_count = 0u;
        uintptr_t slots_arr = 0u;
        if (!read_bytes_locked(info_ptr + kWeaponTuningInfoAmmoSlotCountOffset, &slot_count, sizeof(slot_count)))
            return VISE_ERR_UNAVAILABLE;
        if (slot_count == 0u)
            return VISE_ERR_NOT_SUPPORTED;
        if (!read_ptr(info_ptr + kWeaponTuningInfoAmmoSlotsOffset, slots_arr))
            return VISE_ERR_UNAVAILABLE;
        if (!canonical_aligned(slots_arr, sizeof(uintptr_t)))
            return VISE_ERR_NOT_SUPPORTED;
        uintptr_t slot0 = 0u;
        if (!read_ptr(slots_arr, slot0))
            return VISE_ERR_UNAVAILABLE;
        if (!canonical_aligned(slot0, sizeof(uintptr_t)))
            return VISE_ERR_NOT_SUPPORTED;
        out_slot0 = slot0;
        return VISE_OK;
    };

    auto resolve_optional_ammo_spec = [&](uintptr_t& out_ammo_spec) noexcept -> bool {
        out_ammo_spec = 0u;
        uintptr_t slot0 = 0u;
        if (resolve_ammo_slot0(slot0) != VISE_OK)
            return false;
        uintptr_t spec = 0u;
        if (!read_ptr(slot0 + kWeaponTuningAmmoSlotSpecOffset, spec))
            return false;
        if (!canonical_aligned(spec, sizeof(uintptr_t)))
            return false;
        out_ammo_spec = spec;
        return true;
    };

    uintptr_t block_base = 0u;

    switch (desc.target) {
    case VISE_WEAPON_TUNING_TARGET_WEAPON_INFO:
        block_base = info_ptr;
        break;

    case VISE_WEAPON_TUNING_TARGET_WEAPON_SPEC: {
        if (!read_ptr(info_ptr + kWeaponTuningInfoSpecOffset, block_base))
            return VISE_ERR_UNAVAILABLE;
        if (!canonical_aligned(block_base, sizeof(uintptr_t)))
            return VISE_ERR_NOT_SUPPORTED;
        break;
    }

    case VISE_WEAPON_TUNING_TARGET_ACCURACY_INFO: {
        if (!read_ptr(info_ptr + kWeaponTuningInfoAccuracyOffset, block_base))
            return VISE_ERR_UNAVAILABLE;
        if (!canonical_aligned(block_base, sizeof(uintptr_t)))
            return VISE_ERR_NOT_SUPPORTED;
        break;
    }

    case VISE_WEAPON_TUNING_TARGET_CLIP_ENTRY: {
        uintptr_t clip_container = 0u;
        if (!read_ptr(info_ptr + kWeaponTuningInfoClipContainerOffset, clip_container))
            return VISE_ERR_UNAVAILABLE;
        if (!canonical_aligned(clip_container, sizeof(uintptr_t)))
            return VISE_ERR_NOT_SUPPORTED;
        uint16_t clip_count = 0u;
        if (!read_bytes_locked(clip_container + kWeaponTuningClipContainerCountOffset, &clip_count, sizeof(clip_count)))
            return VISE_ERR_UNAVAILABLE;
        if (clip_count == 0u)
            return VISE_ERR_NOT_SUPPORTED;
        if (!read_ptr(clip_container + kWeaponTuningClipContainerEntriesOffset, block_base))
            return VISE_ERR_UNAVAILABLE;
        if (!canonical_aligned(block_base, sizeof(uintptr_t)))
            return VISE_ERR_NOT_SUPPORTED;
        break;
    }

    case VISE_WEAPON_TUNING_TARGET_AMMO_SPEC: {
        uintptr_t slot0 = 0u;
        const vise_status_t st = resolve_ammo_slot0(slot0);
        if (st != VISE_OK)
            return st;
        if (!read_ptr(slot0 + kWeaponTuningAmmoSlotSpecOffset, block_base))
            return VISE_ERR_UNAVAILABLE;
        if (!canonical_aligned(block_base, sizeof(uintptr_t)))
            return VISE_ERR_NOT_SUPPORTED;
        break;
    }

    case VISE_WEAPON_TUNING_TARGET_AMMO_BALLISTICS_SPEC: {
        uintptr_t slot0 = 0u;
        const vise_status_t st = resolve_ammo_slot0(slot0);
        if (st != VISE_OK)
            return st;
        uintptr_t ballistics = 0u;
        if (!read_ptr(slot0 + kWeaponTuningAmmoSlotBallisticsOffset, ballistics))
            return VISE_ERR_UNAVAILABLE;
        if (!canonical_aligned(ballistics, sizeof(uintptr_t)))
            return VISE_ERR_NOT_SUPPORTED;
        if (!read_ptr(ballistics + kWeaponTuningBallisticsSpecPtrOffset, block_base))
            return VISE_ERR_UNAVAILABLE;
        if (!canonical_aligned(block_base, sizeof(uintptr_t)))
            return VISE_ERR_NOT_SUPPORTED;
        break;
    }

    case VISE_WEAPON_TUNING_TARGET_RANGE_BLOCK: {
        // Matches 0x005FDAC2 & 0x00A153A9: ammo_spec->+0xE8 overrides spec + 0x194.
        uintptr_t ammo_spec = 0u;
        if (resolve_optional_ammo_spec(ammo_spec)) {
            uintptr_t override_blk = 0u;
            if (read_ptr(ammo_spec + kWeaponTuningAmmoSpecRangeBlockOverrideOffset, override_blk) &&
                canonical_aligned(override_blk, sizeof(uint32_t))) {
                block_base = override_blk;
            }
        }
        if (block_base == 0u) {
            uintptr_t spec = 0u;
            if (!read_ptr(info_ptr + kWeaponTuningInfoSpecOffset, spec))
                return VISE_ERR_UNAVAILABLE;
            if (!canonical_aligned(spec, sizeof(uintptr_t)))
                return VISE_ERR_NOT_SUPPORTED;
            if (kWeaponTuningSpecRangeBlockBaseOffset > kMaxValidPtr - spec)
                return VISE_ERR_UNAVAILABLE;
            block_base = spec + kWeaponTuningSpecRangeBlockBaseOffset;
        }
        break;
    }

    case VISE_WEAPON_TUNING_TARGET_FORCE_BLOCK: {
        // Matches 0x00F1784B & 0x032EFDFB: ammo_spec->+0x100 overrides spec + 0xD0.
        uintptr_t ammo_spec = 0u;
        if (resolve_optional_ammo_spec(ammo_spec)) {
            uintptr_t override_blk = 0u;
            if (read_ptr(ammo_spec + kWeaponTuningAmmoSpecForceBlockOverrideOffset, override_blk) &&
                canonical_aligned(override_blk, sizeof(uint32_t))) {
                block_base = override_blk;
            }
        }
        if (block_base == 0u) {
            uintptr_t spec = 0u;
            if (!read_ptr(info_ptr + kWeaponTuningInfoSpecOffset, spec))
                return VISE_ERR_UNAVAILABLE;
            if (!canonical_aligned(spec, sizeof(uintptr_t)))
                return VISE_ERR_NOT_SUPPORTED;
            if (kWeaponTuningSpecForceBlockBaseOffset > kMaxValidPtr - spec)
                return VISE_ERR_UNAVAILABLE;
            block_base = spec + kWeaponTuningSpecForceBlockBaseOffset;
        }
        break;
    }

    default:
        return VISE_ERR_INVALID_ARG;
    }

    if (desc.byte_offset > kMaxValidPtr - block_base)
        return VISE_ERR_UNAVAILABLE;
    const uintptr_t field_addr = block_base + desc.byte_offset;
    if (!range_ok(field_addr, sizeof(uint32_t)))
        return VISE_ERR_UNAVAILABLE;

    out_addr = field_addr;
    return VISE_OK;
}

bool WeaponTuningManager::read_scalar_bits_locked(
    uintptr_t addr, uint32_t& out_bits) const noexcept
{
    uint32_t raw = 0u;
    if (!read_bytes_locked(addr, &raw, sizeof(raw)))
        return false;
    out_bits = raw;
    reads_.fetch_add(1u, std::memory_order_relaxed);
    return true;
}

bool WeaponTuningManager::write_scalar_bits_locked(
    uintptr_t addr, uint32_t bits) const noexcept
{
    if (!write_bytes_locked(addr, &bits, sizeof(bits)))
        return false;
    writes_.fetch_add(1u, std::memory_order_relaxed);
    return true;
}

vise_status_t WeaponTuningManager::list_fields(
    vise_weapon_tuning_field_desc_v1* out,
    uint32_t cap,
    uint32_t* out_count) const noexcept
{
    if (!out_count)
        return VISE_ERR_INVALID_ARG;

    const uint32_t total = static_cast<uint32_t>(kFieldDescriptors.size());
    if (cap == 0u) {
        *out_count = total;
        return VISE_OK;
    }
    if (!out)
        return VISE_ERR_INVALID_ARG;

    const uint32_t count = std::min(cap, total);
    for (uint32_t i = 0u; i < count; ++i) {
        if (out[i].size < sizeof(vise_weapon_tuning_field_desc_v1))
            return VISE_ERR_INVALID_ARG;
    }
    for (uint32_t i = 0u; i < count; ++i)
        fill_c_desc(kFieldDescriptors[i], out[i]);

    *out_count = count;
    return VISE_OK;
}

vise_status_t WeaponTuningManager::find_field(
    std::string_view name,
    vise_weapon_tuning_field_desc_v1* out) const noexcept
{
    if (!out || out->size < sizeof(vise_weapon_tuning_field_desc_v1) || name.empty())
        return VISE_ERR_INVALID_ARG;
    const auto* desc = weapon_tuning_find_field_by_name(name);
    if (!desc)
        return VISE_ERR_NOT_FOUND;
    fill_c_desc(*desc, *out);
    return VISE_OK;
}

vise_status_t WeaponTuningManager::list_weapons(
    uint32_t* out_hashes,
    uint32_t cap,
    uint32_t* out_count) noexcept
{
    if (!out_count)
        return VISE_ERR_INVALID_ARG;
    if (cap > 0u && !out_hashes)
        return VISE_ERR_INVALID_ARG;

    std::lock_guard<std::mutex> lock(mutex_);
    if (!attached_)
        return VISE_ERR_UNAVAILABLE;

    CatalogSnapshot snap{};
    if (!read_catalog_locked(snap))
        return VISE_ERR_UNAVAILABLE;

    std::vector<uint32_t> found;
    if (snap.count > 0u) {
        std::vector<uint32_t> offsets(snap.count);
        const std::size_t offsets_bytes =
            static_cast<std::size_t>(snap.count) * sizeof(uint32_t);
        if (!read_bytes_locked(snap.offsets_ptr, offsets.data(), offsets_bytes))
            return VISE_ERR_UNAVAILABLE;

        found.reserve(snap.count);
        for (uint32_t i = 0u; i < snap.count; ++i) {
            const uint32_t rel = offsets[i];
            if (rel == 0u || rel > kMaxValidPtr - snap.db_base)
                continue;
            const uintptr_t entry_addr = snap.db_base + static_cast<uintptr_t>(rel);
            if (!canonical_aligned(entry_addr, sizeof(uintptr_t)))
                continue;
            uint8_t valid = 0u;
            uint32_t key = 0u;
            uintptr_t info_ptr = 0u;
            if (!read_bytes_locked(entry_addr + kWeaponTuningEntryValidOffset, &valid, sizeof(valid)) ||
                !read_bytes_locked(entry_addr + kWeaponTuningEntryKeyOffset, &key, sizeof(key)) ||
                !read_bytes_locked(entry_addr + kWeaponTuningEntryInfoPtrOffset, &info_ptr, sizeof(info_ptr))) {
                continue;
            }
            if (valid != 0u && key != 0u && canonical_aligned(info_ptr, sizeof(uintptr_t)))
                found.push_back(key);
        }
    }

    const uint32_t total = static_cast<uint32_t>(found.size());
    weapons_discovered_.store(total, std::memory_order_relaxed);

    if (cap == 0u) {
        *out_count = total;
        return VISE_OK;
    }

    const uint32_t written = std::min(cap, total);
    if (written > 0u)
        std::memcpy(out_hashes, found.data(), static_cast<std::size_t>(written) * sizeof(uint32_t));
    *out_count = written;
    return VISE_OK;
}

vise_status_t WeaponTuningManager::get_field(
    uint32_t weapon_hash,
    vise_weapon_tuning_field_id_t field_id,
    vise_weapon_tuning_value_v1* out) noexcept
{
    if (!out || out->size < sizeof(vise_weapon_tuning_value_v1) || weapon_hash == 0u)
        return VISE_ERR_INVALID_ARG;
    const auto* desc = weapon_tuning_find_field(field_id);
    if (!desc)
        return VISE_ERR_INVALID_ARG;

    std::lock_guard<std::mutex> lock(mutex_);
    uintptr_t addr = 0u;
    const vise_status_t st = resolve_field_addr_locked(weapon_hash, *desc, addr);
    if (st != VISE_OK)
        return st;

    uint32_t bits = 0u;
    if (!read_scalar_bits_locked(addr, bits))
        return VISE_ERR_UNAVAILABLE;

    bits_to_value(desc->scalar_type, bits, *out);
    return VISE_OK;
}

vise_status_t WeaponTuningManager::get_original_field(
    uint32_t weapon_hash,
    vise_weapon_tuning_field_id_t field_id,
    vise_weapon_tuning_value_v1* out) noexcept
{
    if (!out || out->size < sizeof(vise_weapon_tuning_value_v1) || weapon_hash == 0u)
        return VISE_ERR_INVALID_ARG;
    const auto* desc = weapon_tuning_find_field(field_id);
    if (!desc)
        return VISE_ERR_INVALID_ARG;

    std::lock_guard<std::mutex> lock(mutex_);
    const SlotKey key{weapon_hash, static_cast<uint32_t>(field_id)};
    const auto it = ledger_.find(key);
    if (it != ledger_.end()) {
        bits_to_value(desc->scalar_type, it->second.original_bits, *out);
        return VISE_OK;
    }

    uintptr_t addr = 0u;
    const vise_status_t st = resolve_field_addr_locked(weapon_hash, *desc, addr);
    if (st != VISE_OK)
        return st;

    uint32_t bits = 0u;
    if (!read_scalar_bits_locked(addr, bits))
        return VISE_ERR_UNAVAILABLE;

    bits_to_value(desc->scalar_type, bits, *out);
    return VISE_OK;
}

vise_status_t WeaponTuningManager::set_field(
    uint64_t owner_id,
    uint32_t weapon_hash,
    vise_weapon_tuning_field_id_t field_id,
    const vise_weapon_tuning_value_v1& value,
    uint32_t flags) noexcept
{
    if (owner_id == 0u || weapon_hash == 0u)
        return VISE_ERR_INVALID_ARG;
    const auto* desc = weapon_tuning_find_field(field_id);
    if (!desc)
        return VISE_ERR_INVALID_ARG;

    uint32_t new_bits = 0u;
    const vise_status_t enc_st = validate_and_encode_value(*desc, value, flags, new_bits);
    if (enc_st != VISE_OK)
        return enc_st;

    std::lock_guard<std::mutex> lock(mutex_);
    uintptr_t addr = 0u;
    const vise_status_t res_st = resolve_field_addr_locked(weapon_hash, *desc, addr);
    if (res_st != VISE_OK)
        return res_st;

    const SlotKey key{weapon_hash, static_cast<uint32_t>(field_id)};
    auto it = ledger_.find(key);
    if (it == ledger_.end()) {
        uint32_t original_bits = 0u;
        if (!read_scalar_bits_locked(addr, original_bits))
            return VISE_ERR_UNAVAILABLE;
        if (!write_scalar_bits_locked(addr, new_bits))
            return VISE_ERR_UNAVAILABLE;

        SlotRecord rec{};
        rec.last_resolved_addr = addr;
        rec.original_bits = original_bits;
        rec.stack.push_back(OwnerOverride{owner_id, new_bits});
        ledger_.emplace(key, std::move(rec));
        return VISE_OK;
    }

    if (!write_scalar_bits_locked(addr, new_bits))
        return VISE_ERR_UNAVAILABLE;

    auto& rec = it->second;
    rec.last_resolved_addr = addr;
    // Last-writer-wins stacking: promote owner_id to top if already present.
    auto existing = std::find_if(
        rec.stack.begin(),
        rec.stack.end(),
        [owner_id](const OwnerOverride& o) noexcept { return o.owner_id == owner_id; });
    if (existing != rec.stack.end())
        rec.stack.erase(existing);
    rec.stack.push_back(OwnerOverride{owner_id, new_bits});
    return VISE_OK;
}

vise_status_t WeaponTuningManager::reset_field(
    uint64_t owner_id,
    uint32_t weapon_hash,
    vise_weapon_tuning_field_id_t field_id) noexcept
{
    if (owner_id == 0u || weapon_hash == 0u)
        return VISE_ERR_INVALID_ARG;
    const auto* desc = weapon_tuning_find_field(field_id);
    if (!desc)
        return VISE_ERR_INVALID_ARG;

    std::lock_guard<std::mutex> lock(mutex_);
    const SlotKey key{weapon_hash, static_cast<uint32_t>(field_id)};
    auto it = ledger_.find(key);
    if (it == ledger_.end())
        return VISE_ERR_NOT_FOUND;

    auto& stack = it->second.stack;
    auto owner_it = std::find_if(
        stack.begin(),
        stack.end(),
        [owner_id](const OwnerOverride& o) noexcept { return o.owner_id == owner_id; });
    if (owner_it == stack.end())
        return VISE_ERR_NOT_FOUND;

    const bool was_top = (owner_it + 1 == stack.end());
    const uint32_t original_bits = it->second.original_bits;
    const uintptr_t fallback_addr = it->second.last_resolved_addr;
    stack.erase(owner_it);

    const uint32_t target_bits = stack.empty() ? original_bits : stack.back().raw_bits;
    if (stack.empty())
        ledger_.erase(it);

    if (was_top) {
        uintptr_t addr = 0u;
        if (resolve_field_addr_locked(weapon_hash, *desc, addr) != VISE_OK)
            addr = fallback_addr;
        if (addr != 0u && write_scalar_bits_locked(addr, target_bits))
            restores_.fetch_add(1u, std::memory_order_relaxed);
    }

    return VISE_OK;
}

uint32_t WeaponTuningManager::clear_owner(uint64_t owner_id) noexcept
{
    if (owner_id == 0u)
        return 0u;

    std::lock_guard<std::mutex> lock(mutex_);
    uint32_t removed = 0u;

    for (auto it = ledger_.begin(); it != ledger_.end(); ) {
        auto& stack = it->second.stack;
        auto owner_it = std::find_if(
            stack.begin(),
            stack.end(),
            [owner_id](const OwnerOverride& o) noexcept { return o.owner_id == owner_id; });
        if (owner_it == stack.end()) {
            ++it;
            continue;
        }

        const bool was_top = (owner_it + 1 == stack.end());
        const uint32_t weapon_hash = it->first.weapon_hash;
        const auto field_id = static_cast<vise_weapon_tuning_field_id_t>(it->first.field_id);
        const uint32_t original_bits = it->second.original_bits;
        const uintptr_t fallback_addr = it->second.last_resolved_addr;

        stack.erase(owner_it);
        ++removed;

        const uint32_t target_bits = stack.empty() ? original_bits : stack.back().raw_bits;
        if (stack.empty())
            it = ledger_.erase(it);
        else
            ++it;

        if (was_top) {
            uintptr_t addr = 0u;
            const auto* desc = weapon_tuning_find_field(field_id);
            if (!desc || resolve_field_addr_locked(weapon_hash, *desc, addr) != VISE_OK)
                addr = fallback_addr;
            if (addr != 0u && write_scalar_bits_locked(addr, target_bits))
                restores_.fetch_add(1u, std::memory_order_relaxed);
        }
    }

    return removed;
}

uint32_t WeaponTuningManager::reset_all_locked() noexcept
{
    uint32_t restored_slots = 0u;
    for (const auto& kv : ledger_) {
        const uint32_t weapon_hash = kv.first.weapon_hash;
        const auto field_id = static_cast<vise_weapon_tuning_field_id_t>(kv.first.field_id);
        const uint32_t original_bits = kv.second.original_bits;
        const uintptr_t fallback_addr = kv.second.last_resolved_addr;

        uintptr_t addr = 0u;
        const auto* desc = weapon_tuning_find_field(field_id);
        if (!desc || resolve_field_addr_locked(weapon_hash, *desc, addr) != VISE_OK)
            addr = fallback_addr;
        if (addr != 0u && write_scalar_bits_locked(addr, original_bits)) {
            restores_.fetch_add(1u, std::memory_order_relaxed);
            ++restored_slots;
        }
    }
    ledger_.clear();
    return restored_slots;
}

uint32_t WeaponTuningManager::reset_all() noexcept
{
    std::lock_guard<std::mutex> lock(mutex_);
    return reset_all_locked();
}

vise_status_t WeaponTuningManager::get_stats(vise_weapon_tuning_stats_v1* out) const noexcept
{
    if (!out || out->size < sizeof(vise_weapon_tuning_stats_v1))
        return VISE_ERR_INVALID_ARG;

    std::lock_guard<std::mutex> lock(mutex_);
    CatalogSnapshot snap{};
    const bool avail = attached_ && read_catalog_locked(snap);

    uint32_t active_overrides = 0u;
    std::unordered_set<uint64_t> owners;
    for (const auto& kv : ledger_) {
        active_overrides += static_cast<uint32_t>(kv.second.stack.size());
        for (const auto& ov : kv.second.stack)
            owners.insert(ov.owner_id);
    }

    std::memset(out, 0, sizeof(*out));
    out->size = static_cast<uint32_t>(sizeof(*out));
    out->available = avail ? 1 : 0;
    out->weapons_discovered = weapons_discovered_.load(std::memory_order_relaxed);
    out->active_overrides = active_overrides;
    out->tracked_slots = static_cast<uint32_t>(ledger_.size());
    out->active_owners = static_cast<uint32_t>(owners.size());
    out->reads = reads_.load(std::memory_order_relaxed);
    out->writes = writes_.load(std::memory_order_relaxed);
    out->restores = restores_.load(std::memory_order_relaxed);
    out->faults = faults_.load(std::memory_order_relaxed);
    return VISE_OK;
}

const vise_weapon_tuning_api_v1* WeaponTuningManager::api() noexcept
{
    return &api_;
}

int WeaponTuningManager::copy_api(void* out_api, uint32_t api_size) noexcept
{
    if (!out_api || api_size < offsetof(vise_weapon_tuning_api_v1, is_available))
        return 0;

    const uint32_t copy_bytes =
        std::min<uint32_t>(api_size, static_cast<uint32_t>(sizeof(vise_weapon_tuning_api_v1)));
    std::memcpy(out_api, &api_, copy_bytes);
    std::memcpy(out_api, &copy_bytes, sizeof(copy_bytes));
    return 1;
}

// ---------------------------------------------------------------------------
// C-ABI v1 static thunks
// ---------------------------------------------------------------------------

int32_t VISE_CALL WeaponTuningManager::api_is_available(void* ctx) noexcept
{
    auto* self = static_cast<WeaponTuningManager*>(ctx);
    return (self && self->is_available()) ? 1 : 0;
}

vise_status_t VISE_CALL WeaponTuningManager::api_list_fields(
    void* ctx,
    vise_weapon_tuning_field_desc_v1* out,
    uint32_t cap,
    uint32_t* out_count) noexcept
{
    auto* self = static_cast<WeaponTuningManager*>(ctx);
    if (!self)
        return VISE_ERR_INVALID_ARG;
    return self->list_fields(out, cap, out_count);
}

vise_status_t VISE_CALL WeaponTuningManager::api_find_field(
    void* ctx,
    const char* name,
    vise_weapon_tuning_field_desc_v1* out) noexcept
{
    auto* self = static_cast<WeaponTuningManager*>(ctx);
    if (!self || !name)
        return VISE_ERR_INVALID_ARG;
    return self->find_field(std::string_view(name), out);
}

vise_status_t VISE_CALL WeaponTuningManager::api_list_weapons(
    void* ctx,
    uint32_t* out_hashes,
    uint32_t cap,
    uint32_t* out_count) noexcept
{
    auto* self = static_cast<WeaponTuningManager*>(ctx);
    if (!self)
        return VISE_ERR_INVALID_ARG;
    return self->list_weapons(out_hashes, cap, out_count);
}

vise_status_t VISE_CALL WeaponTuningManager::api_get_field(
    void* ctx,
    uint32_t weapon_hash,
    uint32_t field_id,
    vise_weapon_tuning_value_v1* out) noexcept
{
    auto* self = static_cast<WeaponTuningManager*>(ctx);
    if (!self)
        return VISE_ERR_INVALID_ARG;
    return self->get_field(
        weapon_hash, static_cast<vise_weapon_tuning_field_id_t>(field_id), out);
}

vise_status_t VISE_CALL WeaponTuningManager::api_get_original_field(
    void* ctx,
    uint32_t weapon_hash,
    uint32_t field_id,
    vise_weapon_tuning_value_v1* out) noexcept
{
    auto* self = static_cast<WeaponTuningManager*>(ctx);
    if (!self)
        return VISE_ERR_INVALID_ARG;
    return self->get_original_field(
        weapon_hash, static_cast<vise_weapon_tuning_field_id_t>(field_id), out);
}

vise_status_t VISE_CALL WeaponTuningManager::api_set_field(
    void* ctx,
    uint64_t owner_id,
    uint32_t weapon_hash,
    uint32_t field_id,
    const vise_weapon_tuning_value_v1* value,
    uint32_t flags) noexcept
{
    auto* self = static_cast<WeaponTuningManager*>(ctx);
    if (!self || !value)
        return VISE_ERR_INVALID_ARG;
    return self->set_field(
        owner_id,
        weapon_hash,
        static_cast<vise_weapon_tuning_field_id_t>(field_id),
        *value,
        flags);
}

vise_status_t VISE_CALL WeaponTuningManager::api_reset_field(
    void* ctx,
    uint64_t owner_id,
    uint32_t weapon_hash,
    uint32_t field_id) noexcept
{
    auto* self = static_cast<WeaponTuningManager*>(ctx);
    if (!self)
        return VISE_ERR_INVALID_ARG;
    return self->reset_field(
        owner_id, weapon_hash, static_cast<vise_weapon_tuning_field_id_t>(field_id));
}

uint32_t VISE_CALL WeaponTuningManager::api_clear_owner(void* ctx, uint64_t owner_id) noexcept
{
    auto* self = static_cast<WeaponTuningManager*>(ctx);
    return self ? self->clear_owner(owner_id) : 0u;
}

uint32_t VISE_CALL WeaponTuningManager::api_reset_all(void* ctx) noexcept
{
    auto* self = static_cast<WeaponTuningManager*>(ctx);
    return self ? self->reset_all() : 0u;
}

vise_status_t VISE_CALL WeaponTuningManager::api_stats(
    void* ctx, vise_weapon_tuning_stats_v1* out) noexcept
{
    auto* self = static_cast<WeaponTuningManager*>(ctx);
    if (!self)
        return VISE_ERR_INVALID_ARG;
    return self->get_stats(out);
}

WeaponTuningManager& weapon_tuning() noexcept
{
    static WeaponTuningManager instance;
    return instance;
}

} // namespace vise::core
