#include "vehicle_handling.hpp"
#include "scarlett_runtime.hpp"

#include <vise/game_call.hpp>

#ifdef _WIN32
#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#ifndef NOMINMAX
#define NOMINMAX
#endif
#include <Windows.h>
#else
#include "vise_menu_platform.hpp"
#include "vise_menu_win32.hpp"
using namespace vise_menu::win32;
#endif

#include <algorithm>
#include <array>
#include <atomic>
#include <cmath>
#include <cstdint>
#include <cstring>
#include <limits>

namespace vise_menu::scarlett {

namespace {

// Verified VI Xbox Series 1.0.2.1 RVAs (docs/re-deep/vehicle-physics-controls-1.0.2.1.md
// and MIT VI-Stance 1.0.2.1 wheel-rig verification).
constexpr uintptr_t kRvaVehResolve      = 0x00D35050u;
constexpr uintptr_t kRvaVehC32Get       = 0x0515D910u;
constexpr uintptr_t kRvaVehWheelGet     = 0x0552ACC0u;
constexpr uintptr_t kRvaWheelHeightSet  = 0x024F1DD0u;
constexpr uintptr_t kRvaWheelVisualH    = 0x053D5CF0u;
constexpr uintptr_t kRvaRigUpdaterA     = 0x05125B00u;
constexpr uintptr_t kRvaRigUpdaterB     = 0x04F527C0u;

constexpr uintptr_t kMaxUserAddr = 0x00007FFFFFFEFFFFull;
constexpr DWORD kReadMask =
    PAGE_READONLY | PAGE_READWRITE | PAGE_WRITECOPY |
    PAGE_EXECUTE_READ | PAGE_EXECUTE_READWRITE | PAGE_EXECUTE_WRITECOPY;
constexpr DWORD kWriteMask =
    PAGE_READWRITE | PAGE_WRITECOPY | PAGE_EXECUTE_READWRITE | PAGE_EXECUTE_WRITECOPY;

constexpr DWORD kExecMask =
    PAGE_EXECUTE | PAGE_EXECUTE_READ | PAGE_EXECUTE_READWRITE | PAGE_EXECUTE_WRITECOPY;

struct RegionCacheEntry {
    uintptr_t base = 0u;
    uintptr_t end = 0u;
    DWORD protect = 0u;
};

struct LocalRegionCache {
    static constexpr size_t kSlots = 8u;
    std::array<RegionCacheEntry, kSlots> entries{};
    size_t count = 0u;
    size_t next_evict = 0u;

    void clear() noexcept {
        count = 0u;
        next_evict = 0u;
    }

    bool check(uintptr_t addr, size_t bytes, DWORD required_mask) noexcept {
        if (addr < 0x10000u || bytes == 0u ||
            addr > std::numeric_limits<uintptr_t>::max() - bytes ||
            (addr + bytes) > (kMaxUserAddr + 1u)) {
            return false;
        }
        const uintptr_t end = addr + bytes;
        for (size_t i = 0u; i < count; ++i) {
            const auto& e = entries[i];
            if (addr >= e.base && end <= e.end) {
                return (e.protect & required_mask) != 0u;
            }
        }
#ifndef _WIN32
        if (!platform::has_virtual_query()) {
            // PengVIn before ABI 1.6 has no region query: the guarded access is the check.
            return true;
        }
#endif
        MEMORY_BASIC_INFORMATION mbi{};
        if (!VirtualQuery(reinterpret_cast<const void*>(addr), &mbi, sizeof(mbi))) {
            return false;
        }
        if (mbi.State != MEM_COMMIT ||
            (mbi.Protect & (PAGE_GUARD | PAGE_NOACCESS)) != 0u) {
            return false;
        }
        const uintptr_t region_base = reinterpret_cast<uintptr_t>(mbi.BaseAddress);
        const uintptr_t region_end = region_base + mbi.RegionSize;
        if (end > region_end) {
            return false;
        }
        const size_t slot = (count < kSlots) ? count++ : (next_evict++ % kSlots);
        entries[slot] = RegionCacheEntry{region_base, region_end, mbi.Protect};
        return (mbi.Protect & required_mask) != 0u;
    }
};

bool addr_in_region(uintptr_t addr, size_t bytes, DWORD required_mask) noexcept {
    if (addr < 0x10000u || bytes == 0u ||
        addr > std::numeric_limits<uintptr_t>::max() - bytes ||
        (addr + bytes) > (kMaxUserAddr + 1u)) {
        return false;
    }
#ifndef _WIN32
    if (!platform::has_virtual_query()) {
        // PengVIn before ABI 1.6 has no region query: the guarded access is the check.
        return true;
    }
#endif
    MEMORY_BASIC_INFORMATION mbi{};
    if (!VirtualQuery(reinterpret_cast<const void*>(addr), &mbi, sizeof(mbi))) {
        return false;
    }
    if (mbi.State != MEM_COMMIT ||
        (mbi.Protect & (PAGE_GUARD | PAGE_NOACCESS)) != 0u ||
        (mbi.Protect & required_mask) == 0u) {
        return false;
    }
    const uintptr_t region_end = reinterpret_cast<uintptr_t>(mbi.BaseAddress) + mbi.RegionSize;
    return (addr + bytes) <= region_end;
}

template <typename T>
bool seh_read_cached(uintptr_t addr, T& out, LocalRegionCache& cache) noexcept {
    if (!cache.check(addr, sizeof(T), kReadMask)) {
        return false;
    }
#if defined(_MSC_VER)
    __try {
        std::memcpy(&out, reinterpret_cast<const void*>(addr), sizeof(T));
        return true;
    } __except (EXCEPTION_EXECUTE_HANDLER) {
        cache.clear();
        return false;
    }
#elif !defined(_WIN32)
    if (!platform::read(addr, &out, sizeof(T))) {
        cache.clear();
        return false;
    }
    return true;
#else
    std::memcpy(&out, reinterpret_cast<const void*>(addr), sizeof(T));
    return true;
#endif
}

template <typename T>
bool seh_read(uintptr_t addr, T& out) noexcept {
    if (!addr_in_region(addr, sizeof(T), kReadMask)) {
        return false;
    }
#if defined(_MSC_VER)
    __try {
        std::memcpy(&out, reinterpret_cast<const void*>(addr), sizeof(T));
        return true;
    } __except (EXCEPTION_EXECUTE_HANDLER) {
        return false;
    }
#elif !defined(_WIN32)
    return platform::read(addr, &out, sizeof(T));
#else
    std::memcpy(&out, reinterpret_cast<const void*>(addr), sizeof(T));
    return true;
#endif
}

template <typename T>
bool seh_write(uintptr_t addr, const T& val) noexcept {
    if (!addr_in_region(addr, sizeof(T), kWriteMask)) {
        return false;
    }
#if defined(_MSC_VER)
    __try {
        std::memcpy(reinterpret_cast<void*>(addr), &val, sizeof(T));
        return true;
    } __except (EXCEPTION_EXECUTE_HANDLER) {
        return false;
    }
#elif !defined(_WIN32)
    return platform::write(addr, &val, sizeof(T));
#else
    std::memcpy(reinterpret_cast<void*>(addr), &val, sizeof(T));
    return true;
#endif
}

bool match_entry_bytes(uintptr_t base, uintptr_t rva, const uint8_t* expected, size_t len,
                       LocalRegionCache& cache) noexcept {
    if (len == 0u || len > 32u || rva >= 0x0B06D000u) {
        return false;
    }
#ifndef _WIN32
    if (!platform::has_virtual_query()) {
        // PengVIn before ABI 1.6 has no page-protection query: the executable check comes
        // from the image's own section table (is_exec_rva), first and last byte.
        uint8_t current[32]{};
        return base == game_image_base() && is_exec_rva(rva) && is_exec_rva(rva + len - 1u) &&
               platform::read(base + rva, current, len) && std::memcmp(current, expected, len) == 0;
    }
#endif
    if (!cache.check(base + rva, len, kExecMask) ||
        !cache.check(base + rva, len, kReadMask)) {
        return false;
    }
    uint8_t actual[32]{};
#if defined(_MSC_VER)
    __try {
        std::memcpy(actual, reinterpret_cast<const void*>(base + rva), len);
    } __except (EXCEPTION_EXECUTE_HANDLER) {
        cache.clear();
        return false;
    }
#elif !defined(_WIN32)
    if (!platform::read(base + rva, actual, len)) {
        cache.clear();
        return false;
    }
#else
    std::memcpy(actual, reinterpret_cast<const void*>(base + rva), len);
#endif
    return std::memcmp(actual, expected, len) == 0;
}

std::atomic<uintptr_t> g_verified_prologue_base{0u};
std::atomic<int> g_verified_prologue_state{0}; // 0 = unchecked, 1 = verified ok, -1 = failed

bool verify_1021_stance_prologues(uintptr_t base) noexcept {
    if (g_verified_prologue_base.load(std::memory_order_acquire) == base) {
        const int st = g_verified_prologue_state.load(std::memory_order_acquire);
        if (st != 0) {
            return st > 0;
        }
    }

    static constexpr uint8_t kSigResolve[]  = {0x56, 0x48, 0x83, 0xEC, 0x20, 0xE8, 0x76, 0x22, 0x70, 0xFF, 0x48, 0x85};
    static constexpr uint8_t kSigC32[]      = {0x89, 0xC8, 0x25, 0x00, 0x00, 0x3E, 0x00, 0x3D, 0x00, 0x00, 0x04, 0x00};
    static constexpr uint8_t kSigWheel[]    = {0x41, 0x89, 0xD0, 0x41, 0x8D, 0x40, 0xE2, 0x83, 0xF8, 0x15, 0x77, 0x21};
    static constexpr uint8_t kSigHeight[]   = {0xC5, 0xFA, 0x11, 0x49, 0x48, 0xE9, 0xE6, 0xFC, 0xD1, 0x02};
    static constexpr uint8_t kSigVisualH[]  = {0x56, 0x48, 0x83, 0xEC, 0x40, 0xC5, 0xF8, 0x29, 0x7C, 0x24, 0x30, 0xC5, 0xF8, 0x29, 0x74, 0x24};
    static constexpr uint8_t kSigRigA[]     = {0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54, 0x56, 0x57, 0x53, 0x48};
    static constexpr uint8_t kSigRigB[]     = {0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54, 0x56, 0x57, 0x55, 0x53};

    LocalRegionCache cache{};
    const bool ok =
        match_entry_bytes(base, kRvaVehResolve,     kSigResolve, sizeof(kSigResolve), cache) &&
        match_entry_bytes(base, kRvaVehC32Get,      kSigC32,     sizeof(kSigC32),     cache) &&
        match_entry_bytes(base, kRvaVehWheelGet,    kSigWheel,   sizeof(kSigWheel),   cache) &&
        match_entry_bytes(base, kRvaWheelHeightSet, kSigHeight,  sizeof(kSigHeight),  cache) &&
        match_entry_bytes(base, kRvaWheelVisualH,   kSigVisualH, sizeof(kSigVisualH), cache) &&
        match_entry_bytes(base, kRvaRigUpdaterA,    kSigRigA,    sizeof(kSigRigA),    cache) &&
        match_entry_bytes(base, kRvaRigUpdaterB,    kSigRigB,    sizeof(kSigRigB),    cache);

    g_verified_prologue_state.store(ok ? 1 : -1, std::memory_order_relaxed);
    g_verified_prologue_base.store(base, std::memory_order_release);
    return ok;
}

bool seh_resolve_four_wheels(uintptr_t base,
                             vise::NativeHandle veh,
                             LocalRegionCache& cache,
                             uintptr_t& out_veh_ptr,
                             uintptr_t& out_c32_ptr,
                             uint64_t& out_model_hash,
                             uint32_t& out_wheel_count,
                             bool& out_native_lowered,
                             std::array<uintptr_t, 4>& out_wheels) noexcept {
    out_veh_ptr = 0u;
    out_c32_ptr = 0u;
    out_model_hash = 0u;
    out_wheel_count = 0u;
    out_native_lowered = false;
    out_wheels = {};
    alignas(16) vise::NativeHandle veh_copy = veh;

#if defined(_MSC_VER)
    __try {
#elif !defined(_WIN32)
    return platform::guarded<bool>([&]() noexcept -> bool {
#endif
        const auto resolve_veh =
            reinterpret_cast<uintptr_t (VISE_GAME_CALL *)(const vise::NativeHandle*)>(base + kRvaVehResolve);
        const auto get_c32 =
            reinterpret_cast<uintptr_t (VISE_GAME_CALL *)(uint32_t)>(base + kRvaVehC32Get);
        const auto get_wheel =
            reinterpret_cast<uintptr_t (VISE_GAME_CALL *)(void*, uint32_t)>(base + kRvaVehWheelGet);

        const uintptr_t veh_ptr = resolve_veh(&veh_copy);
        if (veh_ptr == 0u) {
            return false;
        }
        uintptr_t model_info = 0u;
        uint64_t model_hash = 0u;
        uint32_t ecs_handle = 0u;
        if (!seh_read_cached(veh_ptr + 0x20u, model_info, cache) || model_info == 0u ||
            !seh_read_cached(model_info + 0x60u, model_hash, cache) || model_hash == 0u ||
            !seh_read_cached(veh_ptr + 0x9Cu, ecs_handle, cache) || ecs_handle == 0u) {
            return false;
        }

        const uintptr_t c32 = get_c32(ecs_handle);
        if (c32 == 0u) {
            return false;
        }
        uint32_t wheel_count = 0u;
        uint32_t c32_flags = 0u;
        if (!seh_read_cached(c32 + 0x94u, wheel_count, cache) ||
            !seh_read_cached(c32 + 0x10u, c32_flags, cache)) {
            return false;
        }

        out_veh_ptr = veh_ptr;
        out_c32_ptr = c32;
        out_model_hash = model_hash;
        out_wheel_count = wheel_count;
        out_native_lowered = (c32_flags & 1u) != 0u;

        if (wheel_count != 4u) {
            return true;
        }
        for (size_t i = 0u; i < 4u; ++i) {
            out_wheels[i] = get_wheel(reinterpret_cast<void*>(c32), kFourWheelHierarchyIds[i]);
        }
        return true;
#if defined(_MSC_VER)
    } __except (EXCEPTION_EXECUTE_HANDLER) {
        cache.clear();
        return false;
    }
#elif !defined(_WIN32)
    }, [&]() noexcept {
        cache.clear();
        return false;
    });
#endif
}

bool seh_call_height_setters(uintptr_t base,
                             uintptr_t wheel,
                             uintptr_t runtime,
                             float value) noexcept {
    if (!std::isfinite(value) || std::fabs(value) > 1.0f) {
        return false;
    }
    LocalRegionCache cache{};
    uintptr_t info = 0u;
    float authored = 0.0f;
    float secondary = 0.0f;
    if (!seh_read_cached(runtime + 0x08u, info, cache) || info == 0u ||
        !seh_read_cached(info + 0x9Cu, authored, cache) || !std::isfinite(authored) ||
        !seh_read_cached(runtime + 0x4Cu, secondary, cache) || !std::isfinite(secondary)) {
        return false;
    }
    const float visual_total = authored + value + secondary;
    if (!std::isfinite(visual_total)) {
        return false;
    }

#if defined(_MSC_VER)
    __try {
#elif !defined(_WIN32)
    return platform::guarded<bool>([&]() noexcept -> bool {
#endif
        const auto set_runtime_h =
            reinterpret_cast<void (VISE_GAME_CALL *)(uintptr_t, float)>(base + kRvaWheelHeightSet);
        const auto set_visual_h =
            reinterpret_cast<void (VISE_GAME_CALL *)(uintptr_t, float)>(base + kRvaWheelVisualH);
        set_runtime_h(runtime, value);
        set_visual_h(wheel + 0xC00u, visual_total);
        return true;
#if defined(_MSC_VER)
    } __except (EXCEPTION_EXECUTE_HANDLER) {
        return false;
    }
#elif !defined(_WIN32)
    }, []() noexcept { return false; });
#endif
}

bool ops_is_supported(void*, const char** out_reason) noexcept {
    const uintptr_t base = game_image_base();
    if (base == 0u) {
        if (out_reason) *out_reason = "VI 1.0.2.1 image not mapped";
        return false;
    }
    if (!verify_1021_stance_prologues(base)) {
        if (out_reason) *out_reason = "1.0.2.1 wheel-rig prologue check failed";
        return false;
    }
    if (out_reason) *out_reason = "";
    return true;
}

bool ops_observe_vehicle(void*, vise::NativeHandle veh, ObservedFourWheelVehicle& out) noexcept {
    out = {};
    const uintptr_t base = game_image_base();
    if (base == 0u) {
        return false;
    }
    LocalRegionCache cache{};
    std::array<uintptr_t, 4> wheel_ptrs{};
    if (!seh_resolve_four_wheels(base, veh, cache, out.vehicle_addr, out.c32_addr, out.model_hash,
                                 out.wheel_count, out.native_lowered_mode, wheel_ptrs)) {
        return false;
    }
    if (out.wheel_count != 4u) {
        return false;
    }

    for (size_t i = 0u; i < 4u; ++i) {
        const uintptr_t wheel = wheel_ptrs[i];
        if (wheel == 0u) {
            return false;
        }
        uintptr_t owner = 0u;
        uintptr_t runtime = 0u;
        uintptr_t info = 0u;
        uintptr_t override_ptr = 0u;
        float orig_height = 0.0f;
        float secondary = 0.0f;
        float authored = 0.0f;
        uint32_t capacity = 0u;
        uint32_t count = 0u;
        uint32_t slot = 0u;
        uint32_t rig_flags = 0u;

        if (!seh_read_cached(wheel + 0x1160u, owner, cache) || owner != out.vehicle_addr ||
            !seh_read_cached(wheel + 0x1180u, runtime, cache) || runtime == 0u ||
            !seh_read_cached(runtime + 0x08u, info, cache) || info == 0u ||
            !seh_read_cached(runtime + 0x48u, orig_height, cache) || !std::isfinite(orig_height) || std::fabs(orig_height) > 1.0f ||
            !seh_read_cached(runtime + 0x4Cu, secondary, cache) || !std::isfinite(secondary) ||
            !seh_read_cached(info + 0x9Cu, authored, cache) || !std::isfinite(authored) ||
            !seh_read_cached(wheel + 0xC10u, capacity, cache) || capacity != 7u ||
            !seh_read_cached(wheel + 0xC14u, count, cache) || count == 0u || count > capacity ||
            !seh_read_cached(wheel + 0x1010u, slot, cache) || slot >= count ||
            !seh_read_cached(wheel + 0xC08u, override_ptr, cache) || override_ptr == 0u ||
            !seh_read_cached(wheel + 0x1198u, rig_flags, cache)) {
            return false;
        }

        const uintptr_t root_x_addr = wheel + 0xC60u + static_cast<uintptr_t>(slot) * 0x90u;
        const uintptr_t basis_addr = root_x_addr - 0x30u;

        float orig_x = 0.0f;
        WheelBasisMatrix orig_basis{};
        if (!seh_read_cached(root_x_addr, orig_x, cache) || !std::isfinite(orig_x) || std::fabs(orig_x) > 5.0f ||
            !seh_read_cached(basis_addr, orig_basis, cache) || !wheel_basis_valid(orig_basis)) {
            return false;
        }

        auto& rec = out.wheels[i];
        rec.wheel_addr = wheel;
        rec.runtime_addr = runtime;
        rec.info_addr = info;
        rec.root_x_addr = root_x_addr;
        rec.basis_addr = basis_addr;
        rec.is_left = (i == 0u || i == 2u);
        rec.is_front = (i == 0u || i == 1u);
        rec.stock_height = orig_height;
        rec.applied_height = orig_height;
        rec.stock_x = orig_x;
        rec.applied_track_offset_m = 0.0f;
        rec.stock_basis = orig_basis;
        rec.applied_basis = orig_basis;
    }
    return true;
}

bool ops_read_f32(void*, uintptr_t addr, float& out) noexcept {
    return seh_read(addr, out);
}

bool ops_write_f32(void*, uintptr_t addr, float val) noexcept {
    return seh_write(addr, val);
}

bool ops_read_basis(void*, uintptr_t addr, WheelBasisMatrix& out) noexcept {
    return seh_read(addr, out);
}

bool ops_write_basis(void*, uintptr_t addr, const WheelBasisMatrix& val) noexcept {
    return seh_write(addr, val);
}

bool ops_set_wheel_height(void*, uintptr_t wheel, uintptr_t runtime, float height) noexcept {
    const uintptr_t base = game_image_base();
    if (base == 0u) {
        return false;
    }
    return seh_call_height_setters(base, wheel, runtime, height);
}

bool ops_mark_wheel_rig_dirty(void*, uintptr_t wheel) noexcept {
    const uintptr_t flag_addr = wheel + 0x1199u;
    if (!addr_in_region(flag_addr, 1u, kWriteMask)) {
        return false;
    }
#if defined(_MSC_VER)
    __try {
        auto* flags = reinterpret_cast<volatile uint8_t*>(flag_addr);
        *flags = static_cast<uint8_t>(*flags | 0x08u);
        return true;
    } __except (EXCEPTION_EXECUTE_HANDLER) {
        return false;
    }
#elif !defined(_WIN32)
    // The same read-modify-write through PengVIn's guarded read and write.
    uint8_t flags = 0u;
    if (!platform::read(flag_addr, &flags, 1u)) {
        return false;
    }
    flags = static_cast<uint8_t>(flags | 0x08u);
    return platform::write(flag_addr, &flags, 1u);
#else
    auto* flags = reinterpret_cast<volatile uint8_t*>(flag_addr);
    *flags = static_cast<uint8_t>(*flags | 0x08u);
    return true;
#endif
}

} // namespace

StanceBackendOps vehicle_stance_backend_ops() noexcept {
    StanceBackendOps ops{};
    ops.ctx = nullptr;
    ops.is_supported = &ops_is_supported;
    ops.observe_vehicle = &ops_observe_vehicle;
    ops.read_f32 = &ops_read_f32;
    ops.write_f32 = &ops_write_f32;
    ops.read_basis = &ops_read_basis;
    ops.write_basis = &ops_write_basis;
    ops.set_wheel_height = &ops_set_wheel_height;
    ops.mark_wheel_rig_dirty = &ops_mark_wheel_rig_dirty;
    return ops;
}

bool vehicle_stance_supported() noexcept {
    const char* reason = nullptr;
    return ops_is_supported(nullptr, &reason);
}

} // namespace vise_menu::scarlett
