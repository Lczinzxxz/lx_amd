#include "scarlett_runtime.hpp"
#include "../../scarlett_image.hpp"
#include "carry_spawner_logic.hpp"
#include "first_person_controller.hpp"
#include "ped_catalog_data.hpp"
#include "relationship_logic.hpp"
#include "title_tls_decode.hpp"
#include "wardrobe_catalog_data.hpp"
#include "wardrobe_logic.hpp"

#include <vise/game_call.hpp>

#ifdef _WIN32
#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#ifndef NOMINMAX
#define NOMINMAX
#endif
#include <Windows.h>
#if defined(_MSC_VER)
#include <intrin.h>
#endif
#endif
#if !defined(_WIN32) || defined(PENGVIN_NATIVE)
#include "vise_menu_platform.hpp"
#include "vise_menu_win32.hpp"
#ifndef _WIN32
using namespace vise_menu::win32;
#endif

#include <chrono>
#endif

#include <algorithm>
#include <array>
#include <vector>
#include <atomic>
#include <bit>
#include <cmath>
#include <cstddef>
#include <cstdio>
#include <cstring>
#include <limits>
#include <unordered_map>
#include <unordered_set>

namespace vise_menu::scarlett {

namespace {

// Verified 1.0.2.1 RVAs.
constexpr uintptr_t kRvaEntityGuidLookup     = 0x004372D0u;
constexpr uintptr_t kRvaEntityResolve        = 0x007BA630u;
constexpr uintptr_t kRvaVehicleResolve       = 0x00D35050u;
constexpr uintptr_t kRvaPedResolve           = 0x0526E340u;
constexpr uintptr_t kRvaEntityToGuid         = 0x002A6520u;
constexpr uintptr_t kRvaInventoryById        = 0x004DD470u;
constexpr uintptr_t kRvaLocalPlayerInventory = 0x02EDE700u;
constexpr uintptr_t kRvaItemDefLookup        = 0x03338D40u;
constexpr uintptr_t kRvaInventoryForEach     = 0x02EB7360u;
constexpr uintptr_t kRvaInventoryFindFirst   = 0x02EB7310u;
constexpr uintptr_t kRvaInventoryCbCopy      = 0x008D04C0u;
constexpr uintptr_t kRvaInventoryCbDestroy   = 0x00004380u;
constexpr uintptr_t kRvaWeaponTxSubmit       = 0x02EE4C60u;
constexpr uintptr_t kRvaWeaponInvalidTx      = 0x0AB3CD80u;
constexpr uintptr_t kRvaVehicleCreateSubmit  = 0x04ABE250u;
constexpr uintptr_t kRvaVehiclePoolPtr       = 0x0ABBE8C8u;
constexpr uintptr_t kRvaPedPoolPtr           = 0x0ABB6918u;
constexpr uintptr_t kRvaObjectPoolPtr        = 0x0ABBE2E8u; // Binary-verified CObject_InitPool (0x05AD8EC0, joaat("Object")=0x39958261, stride 0x110)
constexpr uintptr_t kRvaTaskPin              = 0x0381A110u; // Strong-handle pin helper (holder[4], task*)
constexpr uintptr_t kRvaTaskUnpin            = 0x0205D410u; // Strong-handle unpin helper (holder[4], nullptr)
constexpr uintptr_t kRvaVehicleModComp       = 0x04E681D0u;
constexpr uintptr_t kRvaVehicleModCompC1E    = 0x04E68150u;
constexpr uintptr_t kRvaVehicleVisualC16     = 0x04EC8C40u;
constexpr uintptr_t kRvaGetPlateData         = 0x0037D880u;
constexpr uintptr_t kRvaSetPlateText         = 0x038A34C0u;
constexpr uintptr_t kRvaGetPlateText         = 0x012941F0u;
constexpr uintptr_t kRvaApplyPlateShader     = 0x03D3B2B0u;
constexpr uintptr_t kRvaVehicleModPartGet    = 0x01244DC0u;
constexpr uintptr_t kRvaWeatherCount         = 0x0AB45E80u;
constexpr uintptr_t kRvaWeatherTable         = 0x0AB45EB8u;
constexpr uintptr_t kRvaWeatherFrozen        = 0x0AB461D0u;
constexpr uintptr_t kRvaPlayerSwitchInProg        = 0x0A9515A0u;
constexpr uintptr_t kRvaIsRelationshipLevelLocked = 0x045156F0u; // PLAYER::_IS_PROTAGONIST_RELATIONSHIP_LEVEL_LOCKED impl
constexpr uintptr_t kRvaGetCurrentScriptHandler = 0x00A54D90u; // CTheScripts::GetCurrentGtaScriptHandler ([scrThread+0x378])
constexpr uintptr_t kRvaClockPaused             = 0x092E0031u; // u8 g_clockPaused (0x1492E0031; read by CLOCK::_IS_CLOCK_PAUSED)
constexpr uintptr_t kRvaPedLockComp             = 0x051CCAF0u; // CPed* -> PedLockComponent* (lock_table = comp + 0x10)
constexpr uintptr_t kRvaPedLockTableRemove      = 0x019D0A70u; // LockTable::Remove(lock_table, kind, packed_key64)
constexpr uintptr_t kRvaItemDatabaseBase     = 0x0AB83EC0u;
constexpr uintptr_t kRvaModItemCatalog       = 0x0AB83EB8u;
constexpr uintptr_t kRvaVehiclePresetCatalog = 0x0A922F18u;
constexpr uintptr_t kRvaModelSlotArray       = 0x076D5C98u;
constexpr uintptr_t kRvaModelSlotStride      = 0x076D5CA0u;
constexpr uintptr_t kRvaModelMaxSlots        = 0x076D5CA8u;
constexpr uintptr_t kRvaModelOccupiedBitmap  = 0x076D5CC0u;
constexpr uintptr_t kRvaOutfitItemCatCount   = 0x0AB566BCu;
constexpr uintptr_t kRvaOutfitItemCatPtr     = 0x0AB566C0u;
constexpr uintptr_t kRvaOutfitKitCatCount    = 0x0AB5672Cu;
constexpr uintptr_t kRvaOutfitKitCatPtr      = 0x0AB56730u;
constexpr uintptr_t kRvaPresetOutfitGrpCount = 0x0AB567B8u;
constexpr uintptr_t kRvaPresetOutfitGrpPtr   = 0x0AB567C0u;
// g_OutfitCollectionPool is the struct at this RVA (not a pointer).
// 1.0.2.1: count u32 at +0x04 (RVA 0x78A34D4). Entries at +0x08, stride 0x80.
// Entry: item count u32 +0x4C, pair ptr +0x50 (stride 8, hash in the first dword),
// generation u16 +0x78, allocated u8 +0x7A, ready u8 +0x7B (COPY and REMOVE require 1).
constexpr uintptr_t kRvaOutfitCollectionPool    = 0x078A34D0u;
// RequestOutfitCollection(u32 coll, u8 owner=6, const void* done_cb_32B, const void* fail_cb_32B) -> bool
// Prologue: 41 56 56 57 53 48 81 EC 98 00 00 00 89 CE 48 8D
constexpr uintptr_t kRvaOutfitCollectionRequest = 0x027993D0u;
// 1.0.2.1 live MetaPed category removal & look-inventory dressing pipeline (MIT credit: ACDevkit/Kerosene).
constexpr uintptr_t kRvaMetaPedLookup           = 0x00FE83B0u;
constexpr uintptr_t kRvaMetaPedRemoveCategories = 0x027AB720u;
constexpr uintptr_t kRvaLookNewInv              = 0x01AD8D40u;
constexpr uintptr_t kRvaLookAttachPed           = 0x01AD8A60u;
constexpr uintptr_t kRvaLookFillItem            = 0x02772770u;
constexpr uintptr_t kRvaLookOnBuilt             = 0x0384FD20u;
constexpr uintptr_t kRvaLookCopy20              = 0x02FA9450u;
constexpr uintptr_t kRvaLookOnFailedFree        = 0x02799220u;
constexpr uintptr_t kRvaLookCopy4               = 0x013B41F0u;
constexpr uintptr_t kRvaLookDestroyNop          = 0x00004380u;
constexpr uint32_t  kPedBodyType0Key            = 0xF6A70676u;


vise::scarlett::ImageCache g_image;

vise::scarlett::Image game_image() noexcept {
    return vise::scarlett::resolve_image(g_image);
}

// Plate RVA exec gate, keyed by image base. 1 = the four read targets are executable,
// -1 = checked and not. Success sticks for that base so driving does not re-query.
std::atomic<uintptr_t> g_plate_read_exec_base{0};
std::atomic<int> g_plate_read_exec_state{0};
std::atomic<uint64_t> g_plate_read_exec_checked_ms{0};

constexpr uintptr_t kMaxUserAddress = 0x00007FFFFFFEFFFFull;
constexpr DWORD kReadProtectMask =
    PAGE_READONLY | PAGE_READWRITE | PAGE_WRITECOPY |
    PAGE_EXECUTE_READ | PAGE_EXECUTE_READWRITE | PAGE_EXECUTE_WRITECOPY;

bool is_canonical_user_ptr(uintptr_t addr) noexcept {
    return addr >= 0x10000u && addr <= kMaxUserAddress;
}

#ifndef _WIN32
// PengVIn: VirtualQuery is the host's region query (ABI 1.6) and the copies below go through
// its guarded read/write, which fail cleanly where the SEH copies would fault. Hosts before
// ABI 1.6 have no region query: there the guarded access is the whole check.
bool user_range_ok(uintptr_t addr, size_t bytes) noexcept {
    return is_canonical_user_ptr(addr) && bytes != 0u &&
           addr <= std::numeric_limits<uintptr_t>::max() - bytes &&
           (addr + bytes) <= (kMaxUserAddress + 1u);
}
#endif

bool is_readable_region(uintptr_t addr, size_t bytes) noexcept {
    if (!is_canonical_user_ptr(addr) || bytes == 0u) {
        return false;
    }
    if (addr > std::numeric_limits<uintptr_t>::max() - bytes ||
        (addr + bytes) > (kMaxUserAddress + 1u)) {
        return false;
    }
#ifndef _WIN32
    if (!platform::has_virtual_query()) {
        return platform::readable(addr, bytes);
    }
#endif
    MEMORY_BASIC_INFORMATION mbi{};
    if (!VirtualQuery(reinterpret_cast<const void*>(addr), &mbi, sizeof(mbi))) {
        return false;
    }
    if (mbi.State != MEM_COMMIT) {
        return false;
    }
    if ((mbi.Protect & (PAGE_GUARD | PAGE_NOACCESS)) != 0u ||
        (mbi.Protect & kReadProtectMask) == 0u) {
        return false;
    }
    const uintptr_t region_end = reinterpret_cast<uintptr_t>(mbi.BaseAddress) + mbi.RegionSize;
    return (addr + bytes) <= region_end;
}

struct ReadableRegionCache {
    uintptr_t base = 0u;
    uintptr_t end = 0u;
};

bool is_readable_region_cached(uintptr_t addr, size_t bytes, ReadableRegionCache& cache) noexcept {
    if (!is_canonical_user_ptr(addr) || bytes == 0u ||
        addr > std::numeric_limits<uintptr_t>::max() - bytes ||
        (addr + bytes) > (kMaxUserAddress + 1u)) {
        return false;
    }
    if (addr >= cache.base && (addr + bytes) <= cache.end) {
        return true;
    }
#ifndef _WIN32
    if (!platform::has_virtual_query()) {
        return platform::readable(addr, bytes);
    }
#endif
    MEMORY_BASIC_INFORMATION mbi{};
    if (!VirtualQuery(reinterpret_cast<const void*>(addr), &mbi, sizeof(mbi))) {
        return false;
    }
    if (mbi.State != MEM_COMMIT ||
        (mbi.Protect & (PAGE_GUARD | PAGE_NOACCESS)) != 0u ||
        (mbi.Protect & kReadProtectMask) == 0u) {
        return false;
    }
    const uintptr_t region_base = reinterpret_cast<uintptr_t>(mbi.BaseAddress);
    const uintptr_t region_end = region_base + mbi.RegionSize;
    if ((addr + bytes) > region_end) {
        return false;
    }
    cache.base = region_base;
    cache.end = region_end;
    return true;
}

bool safe_read_bytes_cached(uintptr_t addr, void* dst, size_t len, ReadableRegionCache& cache) noexcept {
#ifndef _WIN32
    if (!platform::has_virtual_query()) {
        return user_range_ok(addr, len) && platform::read(addr, dst, len);
    }
#endif
    if (!is_readable_region_cached(addr, len, cache)) {
        return false;
    }
#if defined(_MSC_VER)
    __try {
        std::memcpy(dst, reinterpret_cast<const void*>(addr), len);
        return true;
    } __except (EXCEPTION_EXECUTE_HANDLER) {
        cache = {};
        return false;
    }
#elif !defined(_WIN32)
    if (!platform::read(addr, dst, len)) {
        cache = {};
        return false;
    }
    return true;
#else
    std::memcpy(dst, reinterpret_cast<const void*>(addr), len);
    return true;
#endif
}

bool safe_read_bytes(uintptr_t addr, void* dst, size_t len) noexcept {
#ifndef _WIN32
    if (!platform::has_virtual_query()) {
        return user_range_ok(addr, len) && platform::read(addr, dst, len);
    }
#endif
    if (!is_readable_region(addr, len)) {
        return false;
    }
#if defined(_MSC_VER)
    __try {
        std::memcpy(dst, reinterpret_cast<const void*>(addr), len);
        return true;
    } __except (EXCEPTION_EXECUTE_HANDLER) {
        return false;
    }
#elif !defined(_WIN32)
    return platform::read(addr, dst, len);
#else
    std::memcpy(dst, reinterpret_cast<const void*>(addr), len);
    return true;
#endif
}

bool safe_write_bytes(uintptr_t addr, const void* src, size_t len) noexcept {
    if (!is_canonical_user_ptr(addr) || len == 0u ||
        addr > std::numeric_limits<uintptr_t>::max() - len ||
        (addr + len) > (kMaxUserAddress + 1u)) {
        return false;
    }
#ifndef _WIN32
    if (!platform::has_virtual_query()) {
        return platform::write(addr, src, len);
    }
#endif
    MEMORY_BASIC_INFORMATION mbi{};
    if (!VirtualQuery(reinterpret_cast<const void*>(addr), &mbi, sizeof(mbi))) {
        return false;
    }
    if (mbi.State != MEM_COMMIT || (mbi.Protect & (PAGE_GUARD | PAGE_NOACCESS)) != 0u) {
        return false;
    }
    constexpr DWORD kWriteMask = PAGE_READWRITE | PAGE_WRITECOPY |
                                 PAGE_EXECUTE_READWRITE | PAGE_EXECUTE_WRITECOPY;
    if ((mbi.Protect & kWriteMask) == 0u) {
        return false;
    }
    const uintptr_t region_end = reinterpret_cast<uintptr_t>(mbi.BaseAddress) + mbi.RegionSize;
    if ((addr + len) > region_end) {
        return false;
    }
#if defined(_MSC_VER)
    __try {
        std::memcpy(reinterpret_cast<void*>(addr), src, len);
        return true;
    } __except (EXCEPTION_EXECUTE_HANDLER) {
        return false;
    }
#elif !defined(_WIN32)
    return platform::write(addr, src, len);
#else
    std::memcpy(reinterpret_cast<void*>(addr), src, len);
    return true;
#endif
}

template <typename T>
bool safe_read(uintptr_t addr, T& out) noexcept {
    return safe_read_bytes(addr, &out, sizeof(T));
}

template <typename T>
bool safe_read_cached(uintptr_t addr, T& out, ReadableRegionCache& cache) noexcept {
    return safe_read_bytes_cached(addr, &out, sizeof(T), cache);
}

struct WritableRegionCache {
    uintptr_t base = 0u;
    uintptr_t end = 0u;
};

bool is_writable_region_cached(uintptr_t addr, size_t bytes, WritableRegionCache& cache) noexcept {
    if (!is_canonical_user_ptr(addr) || bytes == 0u ||
        addr > std::numeric_limits<uintptr_t>::max() - bytes ||
        (addr + bytes) > (kMaxUserAddress + 1u)) {
        return false;
    }
    if (addr >= cache.base && (addr + bytes) <= cache.end) {
        return true;
    }
    MEMORY_BASIC_INFORMATION mbi{};
    if (!VirtualQuery(reinterpret_cast<const void*>(addr), &mbi, sizeof(mbi))) {
        return false;
    }
    constexpr DWORD kWriteMask = PAGE_READWRITE | PAGE_WRITECOPY |
                                 PAGE_EXECUTE_READWRITE | PAGE_EXECUTE_WRITECOPY;
    if (mbi.State != MEM_COMMIT ||
        (mbi.Protect & (PAGE_GUARD | PAGE_NOACCESS)) != 0u ||
        (mbi.Protect & kWriteMask) == 0u) {
        return false;
    }
    const uintptr_t region_base = reinterpret_cast<uintptr_t>(mbi.BaseAddress);
    const uintptr_t region_end = region_base + mbi.RegionSize;
    if ((addr + bytes) > region_end) {
        return false;
    }
    cache.base = region_base;
    cache.end = region_end;
    return true;
}

bool safe_write_bytes_cached(uintptr_t addr, const void* src, size_t len, WritableRegionCache& cache) noexcept {
#ifndef _WIN32
    if (!platform::has_virtual_query()) {
        return safe_write_bytes(addr, src, len);
    }
#endif
    if (!is_writable_region_cached(addr, len, cache)) {
        return false;
    }
#if defined(_MSC_VER)
    __try {
        std::memcpy(reinterpret_cast<void*>(addr), src, len);
        return true;
    } __except (EXCEPTION_EXECUTE_HANDLER) {
        cache = {};
        return false;
    }
#elif !defined(_WIN32)
    if (!platform::write(addr, src, len)) {
        cache = {};
        return false;
    }
    return true;
#else
    std::memcpy(reinterpret_cast<void*>(addr), src, len);
    return true;
#endif
}

template <typename T>
bool safe_write(uintptr_t addr, const T& value) noexcept {
    return safe_write_bytes(addr, &value, sizeof(T));
}

template <typename T>
bool safe_write_cached(uintptr_t addr, const T& value, WritableRegionCache& cache) noexcept {
    return safe_write_bytes_cached(addr, &value, sizeof(T), cache);
}

#ifndef _WIN32
// PE64 header offsets (PE/COFF spec), read from the headers PengVIn mapped with the image.
constexpr uint16_t kPeDosMagic         = 0x5A4Du;     // "MZ"
constexpr uintptr_t kPeDosLfanew       = 0x3Cu;
constexpr uint32_t kPeNtSignature      = 0x00004550u; // "PE\0\0"
constexpr uintptr_t kPeNumSections     = 0x06u;       // nt + FileHeader.NumberOfSections
constexpr uintptr_t kPeSizeOfOptional  = 0x14u;       // nt + FileHeader.SizeOfOptionalHeader
constexpr uintptr_t kPeOptional        = 0x18u;       // nt + OptionalHeader
constexpr uintptr_t kPeSectionSize     = 40u;
constexpr uint32_t kPeScnMemExecute    = 0x20000000u;

// nt headers offset of the PE image at `base`, or -1.
int32_t pe_nt_offset(uintptr_t base) noexcept {
    uint16_t magic = 0u;
    int32_t lfanew = -1;
    if (!safe_read(base, magic) || magic != kPeDosMagic ||
        !safe_read(base + kPeDosLfanew, lfanew) || lfanew < 0 || lfanew > 0x1000) {
        return -1;
    }
    uint32_t signature = 0u;
    if (!safe_read(base + static_cast<uintptr_t>(lfanew), signature) || signature != kPeNtSignature) {
        return -1;
    }
    return lfanew;
}

// The image section holding `rva`, when its characteristics mark it executable. This is the
// protection Windows maps the section with; is_exec_rva uses it on PengVIn hosts before
// ABI 1.6, which report no page protections.
bool pe_exec_section_for(uintptr_t base, uintptr_t rva, uintptr_t& out_start, uintptr_t& out_end) noexcept {
    const int32_t nt_off = pe_nt_offset(base);
    if (nt_off < 0) {
        return false;
    }
    const uintptr_t nt = base + static_cast<uintptr_t>(nt_off);
    uint16_t count = 0u;
    uint16_t opt_size = 0u;
    if (!safe_read(nt + kPeNumSections, count) || !safe_read(nt + kPeSizeOfOptional, opt_size)) {
        return false;
    }
    const uintptr_t table = nt + kPeOptional + opt_size;
    for (uint16_t i = 0u; i < count; ++i) {
        const uintptr_t sec = table + static_cast<uintptr_t>(i) * kPeSectionSize;
        uint32_t vsize = 0u;
        uint32_t va = 0u;
        uint32_t characteristics = 0u;
        if (!safe_read(sec + 8u, vsize) || !safe_read(sec + 12u, va) || !safe_read(sec + 36u, characteristics)) {
            return false;
        }
        if (rva >= va && rva < static_cast<uintptr_t>(va) + vsize) {
            if ((characteristics & kPeScnMemExecute) == 0u) {
                return false;
            }
            out_start = base + va;
            out_end = base + va + vsize;
            return true;
        }
    }
    return false;
}
#endif
// ---------------------------------------------------------------------------
// SEH-isolated raw engine thunks (strictly POD arguments, no C++ unwind)
// ---------------------------------------------------------------------------

struct InventoryItemLayout {
    uint8_t pad[0x18];
    int64_t quantity;
};
static_assert(offsetof(InventoryItemLayout, quantity) == 0x18);

struct alignas(16) InventoryFindCtx {
    InventoryItemLayout** out_item;
    uint32_t key_filter;
    uint32_t name_hash;
    uint8_t pad[0x40];
    bool (*callback)(InventoryFindCtx*, void*, uint32_t);
    void* copy;
    void* destroy;
    uint64_t pad_tail;
};
static_assert(offsetof(InventoryFindCtx, out_item) == 0x00);
static_assert(offsetof(InventoryFindCtx, name_hash) == 0x0C);
static_assert(offsetof(InventoryFindCtx, callback) == 0x50);
static_assert(offsetof(InventoryFindCtx, copy) == 0x58);
static_assert(offsetof(InventoryFindCtx, destroy) == 0x60);
static_assert(sizeof(InventoryFindCtx) == 0x70);

bool seh_find_cash_item(uintptr_t base, uint32_t pathset_hash, InventoryItemLayout** out_item) noexcept {
    *out_item = nullptr;
#if defined(_MSC_VER)
    __try {
#elif !defined(_WIN32)
    return platform::guarded<bool>([&]() noexcept -> bool {
#endif
        const auto get_local_inv = reinterpret_cast<void* (VISE_GAME_CALL *)()>(base + kRvaLocalPlayerInventory);
        const auto get_item_def = reinterpret_cast<const void* (VISE_GAME_CALL *)(uint32_t)>(base + kRvaItemDefLookup);
        const auto for_each = reinterpret_cast<void (VISE_GAME_CALL *)(void*, const void*, InventoryFindCtx*)>(
            base + kRvaInventoryForEach);
        void* inv = get_local_inv();
        if (!inv) {
            return false;
        }
        const void* def = get_item_def(pathset_hash);
        if (!def) {
            return false;
        }
        InventoryFindCtx ctx{};
        ctx.out_item = out_item;
        ctx.name_hash = kCurrencyCashHash;
        ctx.callback = reinterpret_cast<decltype(ctx.callback)>(base + kRvaInventoryFindFirst);
        ctx.copy = reinterpret_cast<void*>(base + kRvaInventoryCbCopy);
        ctx.destroy = reinterpret_cast<void*>(base + kRvaInventoryCbDestroy);
        for_each(inv, def, &ctx);
        return (*out_item != nullptr);
#if defined(_MSC_VER)
    } __except (EXCEPTION_EXECUTE_HANDLER) {
        *out_item = nullptr;
        return false;
    }
#elif !defined(_WIN32)
    }, [&]() noexcept {
        *out_item = nullptr;
        return false;
    });
#endif
}

struct alignas(16) ScarlettVec3 {
    float x;
    float y;
    float z;
    float pad;
};
static_assert(sizeof(ScarlettVec3) == 16);

struct alignas(16) VehicleCreateRequest {
    uint64_t model;
    uint32_t random_type;
    uint32_t reserved0;
    void* variation;
    uint32_t variation_hash;
    int32_t region;
    ScarlettVec3 position;
    float heading;
    float ground_offset;
    uint8_t flags[0x18];
    float tuning;
    float placement_radius;
    uint64_t reserved1;
    uint32_t mod_capacity;
    uint32_t mod_count;
    uint32_t* mods;
    uint32_t inline_mods[9];
    uint32_t reserved2[3];
    ScarlettVec3 rotation;
    uint32_t script_hash;
    int32_t source_index;
    float extra_tuning;
    uint32_t reserved3;
};
static_assert(sizeof(VehicleCreateRequest) == 0xC0);
static_assert(offsetof(VehicleCreateRequest, position) == 0x20);
static_assert(offsetof(VehicleCreateRequest, mods) == 0x68);
static_assert(offsetof(VehicleCreateRequest, inline_mods) == 0x70);
static_assert(offsetof(VehicleCreateRequest, extra_tuning) == 0xB8);

struct RawVehiclePool {
    uintptr_t storage;
    uint32_t stride;
    uint32_t capacity;
    uint32_t used;
    uint32_t reserved;
    uintptr_t pages;
    uint64_t free_head;
    uintptr_t slots;
    uint32_t mask;
    uint32_t padding;
};
static_assert(sizeof(RawVehiclePool) == 0x38);
static_assert(offsetof(RawVehiclePool, slots) == 0x28);

uint32_t seh_submit_vehicle_create(uintptr_t base,
                                   VehicleCreateRequest* req,
                                   int* out_status) noexcept {
    alignas(16) uintptr_t empty_callbacks[12]{};
#if defined(_MSC_VER)
    __try {
#elif !defined(_WIN32)
    return platform::guarded<uint32_t>([&]() noexcept -> uint32_t {
#endif
        const auto submit_fn =
            reinterpret_cast<uint32_t (VISE_GAME_CALL *)(VehicleCreateRequest*, const void*, int*)>(
                base + kRvaVehicleCreateSubmit);
        return submit_fn(req, empty_callbacks, out_status);
#if defined(_MSC_VER)
    } __except (EXCEPTION_EXECUTE_HANDLER) {
        *out_status = -1;
        return 0xFFFFFFFFu;
    }
#elif !defined(_WIN32)
    }, [&]() noexcept {
        *out_status = -1;
        return 0xFFFFFFFFu;
    });
#endif
}

bool seh_request_outfit_collection(uintptr_t base, uint32_t coll) noexcept {
    // Verify 1.0.2.1 prologue of 0x027993D0 before calling directly.
    static constexpr uint8_t kExpectedPrologue[12] = {
        0x41u, 0x56u, 0x56u, 0x57u, 0x53u, 0x48u, 0x81u, 0xECu, 0x98u, 0x00u, 0x00u, 0x00u
    };
    uint8_t actual[12]{};
    if (!safe_read_bytes(base + kRvaOutfitCollectionRequest, actual, sizeof(actual)) ||
        std::memcmp(actual, kExpectedPrologue, sizeof(actual)) != 0) {
        return false;
    }
    alignas(32) uint8_t zero_done_cb[32]{};
    alignas(32) uint8_t zero_fail_cb[32]{};
#if defined(_MSC_VER)
    __try {
#elif !defined(_WIN32)
    return platform::guarded<bool>([&]() noexcept -> bool {
#endif
        const auto fn = reinterpret_cast<bool (VISE_GAME_CALL *)(uint32_t, uint8_t, const void*, const void*)>(
            base + kRvaOutfitCollectionRequest);
        return fn(coll, static_cast<uint8_t>(6u), zero_done_cb, zero_fail_cb);
#if defined(_MSC_VER)
    } __except (EXCEPTION_EXECUTE_HANDLER) {
        return false;
    }
#elif !defined(_WIN32)
    }, []() noexcept { return false; });
#endif
}

struct MetaPedCategorySlice {
    const uint32_t* categories;
    uint32_t count;
    uint32_t reserved;
};
static_assert(sizeof(MetaPedCategorySlice) == 16, "MetaPedCategorySlice layout");

struct GameLookDelegate {
    const void* ctx;
    uint64_t invoke;
    uint64_t copy;
    uint64_t destroy;
};
static_assert(sizeof(GameLookDelegate) == 32, "GameLookDelegate layout");

#pragma pack(push, 4)
struct GameLookBuiltCtx {
    uint32_t ped_handle;
    uint32_t inv_id;
    uint8_t flag;
    uint8_t pad[3];
    uint32_t ref[2];
};
#pragma pack(pop)
static_assert(sizeof(GameLookBuiltCtx) == 0x14, "GameLookBuiltCtx layout");

bool matches_code_prologue(uintptr_t base, uintptr_t rva, const uint8_t* expected, size_t len) noexcept {
    if (base == 0u || len == 0u || len > 32u) {
        return false;
    }
    uint8_t actual[32]{};
    return safe_read_bytes(base + rva, actual, len) && std::memcmp(actual, expected, len) == 0;
}

bool verify_metaped_remove_prologues(uintptr_t base) noexcept {
    static constexpr uint8_t kResolveSig[] = {0x56u, 0x48u, 0x83u, 0xECu, 0x20u, 0xE8u};
    static constexpr uint8_t kMetaSig[]    = {0x89u, 0xC8u, 0x25u, 0x00u, 0x00u, 0x3Eu, 0x00u, 0x3Du, 0x00u, 0x00u, 0x06u, 0x00u};
    static constexpr uint8_t kRemoveSig[]  = {
        0x41u, 0x56u, 0x56u, 0x57u, 0x55u, 0x53u, 0x48u, 0x83u, 0xECu, 0x30u,
        0x48u, 0x85u, 0xC9u, 0x74u, 0x48u, 0x83u
    };
    return matches_code_prologue(base, kRvaPedResolve, kResolveSig, sizeof(kResolveSig)) &&
           matches_code_prologue(base, kRvaMetaPedLookup, kMetaSig, sizeof(kMetaSig)) &&
           matches_code_prologue(base, kRvaMetaPedRemoveCategories, kRemoveSig, sizeof(kRemoveSig));
}

bool verify_live_dress_prologues(uintptr_t base) noexcept {
    static constexpr uint8_t kResolveSig[] = {0x56u, 0x48u, 0x83u, 0xECu, 0x20u, 0xE8u};
    static constexpr uint8_t kNewInvSig[]  = {0x56u, 0x57u, 0x53u, 0x48u, 0x83u, 0xECu, 0x20u, 0x48u, 0x89u, 0xCEu};
    static constexpr uint8_t kAttachSig[]  = {0x41u, 0xB0u, 0x02u, 0xE9u, 0xA8u, 0x03u, 0x00u, 0x00u};
    static constexpr uint8_t kFillSig[]    = {
        0x55u, 0x41u, 0x57u, 0x41u, 0x56u, 0x41u, 0x55u, 0x41u,
        0x54u, 0x56u, 0x57u, 0x53u, 0x48u, 0x81u, 0xECu, 0xA8u
    };
    static constexpr uint8_t kBuildSig[]   = {
        0x41u, 0x56u, 0x56u, 0x57u, 0x53u, 0x48u, 0x81u, 0xECu,
        0x98u, 0x00u, 0x00u, 0x00u, 0x89u, 0xCEu
    };
    static constexpr uint8_t kBuiltSig[]   = {
        0x56u, 0x57u, 0x48u, 0x83u, 0xECu, 0x78u, 0x44u, 0x8Bu,
        0x01u, 0x49u, 0x81u, 0xF8u, 0xFFu, 0xFFu, 0x01u, 0x00u
    };
    static constexpr uint8_t kCopy20Sig[]  = {0x48u, 0x85u, 0xC9u, 0x74u, 0x0Eu, 0x8Bu, 0x02u, 0x89u, 0x01u};
    static constexpr uint8_t kFailedSig[]  = {0x8Bu, 0x09u, 0xE9u, 0x99u, 0x92u, 0xFDu, 0xFFu};
    static constexpr uint8_t kCopy4Sig[]   = {0x48u, 0x85u, 0xC9u, 0x74u, 0x04u, 0x8Bu, 0x02u, 0x89u, 0x01u, 0xC3u};
    static constexpr uint8_t kNopSig[]     = {0xC3u};
    return matches_code_prologue(base, kRvaPedResolve, kResolveSig, sizeof(kResolveSig)) &&
           matches_code_prologue(base, kRvaLookNewInv, kNewInvSig, sizeof(kNewInvSig)) &&
           matches_code_prologue(base, kRvaLookAttachPed, kAttachSig, sizeof(kAttachSig)) &&
           matches_code_prologue(base, kRvaLookFillItem, kFillSig, sizeof(kFillSig)) &&
           matches_code_prologue(base, kRvaOutfitCollectionRequest, kBuildSig, sizeof(kBuildSig)) &&
           matches_code_prologue(base, kRvaLookOnBuilt, kBuiltSig, sizeof(kBuiltSig)) &&
           matches_code_prologue(base, kRvaLookCopy20, kCopy20Sig, sizeof(kCopy20Sig)) &&
           matches_code_prologue(base, kRvaLookOnFailedFree, kFailedSig, sizeof(kFailedSig)) &&
           matches_code_prologue(base, kRvaLookCopy4, kCopy4Sig, sizeof(kCopy4Sig)) &&
           matches_code_prologue(base, kRvaLookDestroyNop, kNopSig, sizeof(kNopSig));
}

bool seh_metaped_remove_categories(uintptr_t base,
                                   uintptr_t cped,
                                   const uint32_t* categories,
                                   uint32_t count) noexcept {
    const MetaPedCategorySlice slice{categories, count, 0u};
#if defined(_MSC_VER)
    __try {
#elif !defined(_WIN32)
    return platform::guarded<bool>([&]() noexcept -> bool {
#endif
        const auto fn = reinterpret_cast<void (VISE_GAME_CALL *)(uintptr_t, const MetaPedCategorySlice*, void*, uint8_t)>(
            base + kRvaMetaPedRemoveCategories);
        fn(cped, &slice, nullptr, static_cast<uint8_t>(0x1Du));
        return true;
#if defined(_MSC_VER)
    } __except (EXCEPTION_EXECUTE_HANDLER) {
        return false;
    }
#elif !defined(_WIN32)
    }, []() noexcept { return false; });
#endif
}

int seh_dress_ped_live(uintptr_t base,
                       uintptr_t cped,
                       const uint32_t* ref_pairs,
                       uint32_t pair_count,
                       int* out_step,
                       uint32_t* out_last_fill_rc) noexcept {
    if (out_step != nullptr) {
        *out_step = 0;
    }
    if (out_last_fill_rc != nullptr) {
        *out_last_fill_rc = 0u;
    }
#if defined(_MSC_VER)
    __try {
#elif !defined(_WIN32)
    return platform::guarded<int>([&]() noexcept -> int {
#endif
        const uintptr_t pool = *reinterpret_cast<const uintptr_t*>(base + kRvaPedPoolPtr);
        if (pool < 0x10000u) {
            return 0;
        }
        const uintptr_t pool_base = *reinterpret_cast<const uintptr_t*>(pool);
        const uint32_t stride = *reinterpret_cast<const uint32_t*>(pool + 0x08u);
        const uintptr_t flags = *reinterpret_cast<const uintptr_t*>(pool + 0x28u);
        if (pool_base < 0x10000u || stride == 0u || flags < 0x10000u || cped < pool_base) {
            return 0;
        }
        const uint32_t idx = static_cast<uint32_t>((cped - pool_base) / stride) & 0x1FFFFu;
        const uint32_t ped_handle =
            (*reinterpret_cast<const uint32_t*>(flags + static_cast<uintptr_t>(idx) * 4u) & 0xFFFE0000u) | idx;

        if (out_step != nullptr) *out_step = 1;
        uint32_t inv_id = 0xFFFFFFFFu;
        uint8_t created = 0u;
        const auto new_inv = reinterpret_cast<uint64_t (VISE_GAME_CALL *)(uint32_t*, uint8_t*, uint8_t)>(
            base + kRvaLookNewInv);
        (void)new_inv(&inv_id, &created, static_cast<uint8_t>(2u));
        if ((inv_id & 0xFFFFu) == 0xFFFFu) {
            return 0;
        }

        const auto free_inv = reinterpret_cast<void (VISE_GAME_CALL *)(const uint32_t*)>(base + kRvaLookOnFailedFree);

        if (out_step != nullptr) *out_step = 2;
        const auto attach_ped = reinterpret_cast<uint8_t (VISE_GAME_CALL *)(uintptr_t, uint32_t)>(base + kRvaLookAttachPed);
        if (!attach_ped(cped, inv_id)) {
            free_inv(&inv_id);
            return 0;
        }

        if (out_step != nullptr) *out_step = 3;
        const auto fill_item = reinterpret_cast<uint64_t (VISE_GAME_CALL *)(
            uint32_t, uintptr_t, const uint32_t*, uint64_t, uint64_t, uint32_t)>(base + kRvaLookFillItem);
        uint32_t last_rc = 0u;
        if (pair_count == 0u || ref_pairs == nullptr) {
            last_rc = static_cast<uint32_t>(fill_item(inv_id, cped, nullptr, 0u, 0u, 0u));
        } else {
            for (uint32_t i = 0u; i < pair_count; ++i) {
                last_rc = static_cast<uint32_t>(
                    fill_item(inv_id, cped, ref_pairs + static_cast<size_t>(i) * 2u, 0u, 0u, 0u));
            }
        }
        if (out_last_fill_rc != nullptr) {
            *out_last_fill_rc = last_rc;
        }

        if (out_step != nullptr) *out_step = 4;
        const GameLookBuiltCtx built_ctx{ped_handle, inv_id, 0u, {0u, 0u, 0u}, {0u, 0u}};
        const uint32_t failed_ctx = inv_id;
        const GameLookDelegate on_built{
            &built_ctx,
            static_cast<uint64_t>(base + kRvaLookOnBuilt),
            static_cast<uint64_t>(base + kRvaLookCopy20),
            static_cast<uint64_t>(base + kRvaLookDestroyNop),
        };
        const GameLookDelegate on_failed{
            &failed_ctx,
            static_cast<uint64_t>(base + kRvaLookOnFailedFree),
            static_cast<uint64_t>(base + kRvaLookCopy4),
            static_cast<uint64_t>(base + kRvaLookDestroyNop),
        };
        const auto build_fn = reinterpret_cast<uint8_t (VISE_GAME_CALL *)(
            uint32_t, uint8_t, const GameLookDelegate*, const GameLookDelegate*)>(
            base + kRvaOutfitCollectionRequest);
        if (!build_fn(inv_id, static_cast<uint8_t>(1u), &on_built, &on_failed)) {
            free_inv(&inv_id);
            return 0;
        }
        if (out_step != nullptr) *out_step = 5;
        return 1;
#if defined(_MSC_VER)
    } __except (EXCEPTION_EXECUTE_HANDLER) {
        return -1;
    }
#elif !defined(_WIN32)
    }, []() noexcept { return -1; });
#endif
}

vise::NativeHandle seh_entity_to_guid(uintptr_t base, uintptr_t entity_ptr) noexcept {
    alignas(16) vise::NativeHandle out{};
#if defined(_MSC_VER)
    __try {
#elif !defined(_WIN32)
    return platform::guarded<vise::NativeHandle>([&]() noexcept -> vise::NativeHandle {
#endif
        const auto fn = reinterpret_cast<void (VISE_GAME_CALL *)(void*, vise::NativeHandle*, int)>(
            base + kRvaEntityToGuid);
        fn(reinterpret_cast<void*>(entity_ptr), &out, 2);
        return out;
#if defined(_MSC_VER)
    } __except (EXCEPTION_EXECUTE_HANDLER) {
        return {};
    }
#elif !defined(_WIN32)
    }, []() noexcept { return vise::NativeHandle{}; });
#endif
}

uintptr_t seh_resolve_entity(uintptr_t base, uintptr_t rva, vise::NativeHandle guid) noexcept {
    alignas(16) vise::NativeHandle copy = guid;
#if defined(_MSC_VER)
    __try {
#elif !defined(_WIN32)
    return platform::guarded<uintptr_t>([&]() noexcept -> uintptr_t {
#endif
        const auto fn = reinterpret_cast<uintptr_t (VISE_GAME_CALL *)(const vise::NativeHandle*)>(base + rva);
        return fn(&copy);
#if defined(_MSC_VER)
    } __except (EXCEPTION_EXECUTE_HANDLER) {
        return 0u;
    }
#elif !defined(_WIN32)
    }, []() noexcept -> uintptr_t { return 0u; });
#endif
}

uintptr_t seh_call_u32_to_ptr(uintptr_t base, uintptr_t rva, uint32_t id) noexcept {
#if defined(_MSC_VER)
    __try {
#elif !defined(_WIN32)
    return platform::guarded<uintptr_t>([&]() noexcept -> uintptr_t {
#endif
        const auto fn = reinterpret_cast<uintptr_t (VISE_GAME_CALL *)(uint32_t)>(base + rva);
        return fn(id);
#if defined(_MSC_VER)
    } __except (EXCEPTION_EXECUTE_HANDLER) {
        return 0u;
    }
#elif !defined(_WIN32)
    }, []() noexcept -> uintptr_t { return 0u; });
#endif
}

uintptr_t seh_call_void_to_ptr(uintptr_t base, uintptr_t rva) noexcept {
#if defined(_MSC_VER)
    __try {
#elif !defined(_WIN32)
    return platform::guarded<uintptr_t>([&]() noexcept -> uintptr_t {
#endif
        const auto fn = reinterpret_cast<uintptr_t (VISE_GAME_CALL *)()>(base + rva);
        return fn();
#if defined(_MSC_VER)
    } __except (EXCEPTION_EXECUTE_HANDLER) {
        return 0u;
    }
#elif !defined(_WIN32)
    }, []() noexcept -> uintptr_t { return 0u; });
#endif
}

struct alignas(16) WeaponAcquireRequest {
    uint8_t reserved[0x28];
    uint64_t slot_override;
    uint8_t context[0x34];
    uint32_t weapon_key;
    uint32_t source_context;
    uint32_t source_inventory;
    uint32_t reason;
    uint32_t ammo_quantity;
    uint32_t slot_key;
    uint32_t reserved_after_slot;
    uint8_t flags[8];
    uint8_t pad_tail[8];
};
static_assert(offsetof(WeaponAcquireRequest, weapon_key) == 0x64);
static_assert(offsetof(WeaponAcquireRequest, reason) == 0x70);
static_assert(offsetof(WeaponAcquireRequest, flags) == 0x80);
static_assert(sizeof(WeaponAcquireRequest) == 0x90);

bool seh_submit_weapon_acquire(uintptr_t base,
                               vise::NativeHandle ped,
                               uint32_t weapon_key,
                               uint32_t ammo_quantity,
                               uint32_t invalid_tx) noexcept {
    alignas(16) vise::NativeHandle ped_copy = ped;
    WeaponAcquireRequest req{};
    req.slot_override = 0x100000001ULL;
    req.weapon_key = weapon_key;
    req.reason = 0xE5191663u;
    req.ammo_quantity = ammo_quantity;
    req.slot_key = 0xA1212100u;

    alignas(16) uint64_t empty_callback[13]{};
    uint32_t tx = invalid_tx;
#if defined(_MSC_VER)
    __try {
#elif !defined(_WIN32)
    return platform::guarded<bool>([&]() noexcept -> bool {
#endif
        const auto resolve_ped =
            reinterpret_cast<void* (VISE_GAME_CALL *)(const vise::NativeHandle*)>(base + kRvaPedResolve);
        const auto get_inv = reinterpret_cast<void* (VISE_GAME_CALL *)(uint32_t)>(base + kRvaInventoryById);
        const uintptr_t entity = reinterpret_cast<uintptr_t>(resolve_ped(&ped_copy));
        uint32_t entity_id = 0u;
        if (entity == 0u || !safe_read(entity + 0x9Cu, entity_id)) {
            return false;
        }
        const uintptr_t inv = reinterpret_cast<uintptr_t>(get_inv(entity_id));
        if (inv == 0u) {
            return false;
        }
        const auto submit =
            reinterpret_cast<void (VISE_GAME_CALL *)(void*, uint32_t*, WeaponAcquireRequest*, void*)>(
                base + kRvaWeaponTxSubmit);
        submit(reinterpret_cast<void*>(inv + 0x190u), &tx, &req, empty_callback);
        return tx != invalid_tx;
#if defined(_MSC_VER)
    } __except (EXCEPTION_EXECUTE_HANDLER) {
        return false;
    }
#elif !defined(_WIN32)
    }, []() noexcept { return false; });
#endif
}

bool seh_read_vehicle_mod_part(uintptr_t base,
                               uint32_t entity_id,
                               uint32_t category_hash,
                               uint32_t* out_part) noexcept {
    *out_part = 0u;
#if defined(_MSC_VER)
    __try {
#elif !defined(_WIN32)
    return platform::guarded<bool>([&]() noexcept -> bool {
#endif
        const auto fn = reinterpret_cast<void (VISE_GAME_CALL *)(uint32_t*, uint32_t, uint32_t)>(
            base + kRvaVehicleModPartGet);
        fn(out_part, entity_id, category_hash);
        return true;
#if defined(_MSC_VER)
    } __except (EXCEPTION_EXECUTE_HANDLER) {
        *out_part = 0u;
        return false;
    }
#elif !defined(_WIN32)
    }, [&]() noexcept {
        *out_part = 0u;
        return false;
    });
#endif
}

// One slot per pointer class. A single-slot ReadableRegionCache would miss on the
// next address and call VirtualQuery again every HUD refresh.
struct PlateReadRegions {
    uintptr_t image_base = 0;
    ReadableRegionCache vehicle{};
    ReadableRegionCache visual{};
    ReadableRegionCache plate{};
    ReadableRegionCache text{};

    void use_base(uintptr_t base) noexcept {
        if (image_base == base) {
            return;
        }
        image_base = base;
        vehicle = {};
        visual = {};
        plate = {};
        text = {};
    }

    void clear() noexcept {
        vehicle = {};
        visual = {};
        plate = {};
        text = {};
    }
};

thread_local PlateReadRegions g_plate_regions{};

bool plate_read_exec_ready(uintptr_t base) noexcept {
    constexpr uint64_t kPlateRecheckMs = 5000u;
    if (base == 0u) {
        return false;
    }
#ifdef _WIN32
    const uint64_t now = GetTickCount64();
#else
    const uint64_t now = platform::tick_ms();
#endif
    if (g_plate_read_exec_base.load(std::memory_order_acquire) == base) {
        const int state = g_plate_read_exec_state.load(std::memory_order_acquire);
        if (state > 0) {
            return true;
        }
        if (state < 0) {
            const uint64_t checked = g_plate_read_exec_checked_ms.load(std::memory_order_acquire);
            if (checked != 0u && (now - checked) < kPlateRecheckMs) {
                return false;
            }
        }
    }
    const bool ok = is_exec_rva(kRvaVehicleResolve) &&
                    is_exec_rva(kRvaVehicleVisualC16) &&
                    is_exec_rva(kRvaGetPlateData) &&
                    is_exec_rva(kRvaGetPlateText);
    g_plate_read_exec_base.store(base, std::memory_order_release);
    g_plate_read_exec_state.store(ok ? 1 : -1, std::memory_order_release);
    g_plate_read_exec_checked_ms.store(now, std::memory_order_release);
    return ok;
}

bool seh_read_vehicle_plate_text(uintptr_t base,
                                 vise::NativeHandle vehicle,
                                 char out_buf[9]) noexcept {
    std::memset(out_buf, 0, 9u);
    g_plate_regions.use_base(base);
    alignas(16) vise::NativeHandle veh_copy = vehicle;
#if defined(_MSC_VER)
    __try {
#elif !defined(_WIN32)
    return platform::guarded<bool>([&]() noexcept -> bool {
#endif
        const auto resolve_veh =
            reinterpret_cast<uintptr_t (VISE_GAME_CALL *)(const vise::NativeHandle*)>(base + kRvaVehicleResolve);
        const auto get_c16 =
            reinterpret_cast<uintptr_t (VISE_GAME_CALL *)(uint32_t)>(base + kRvaVehicleVisualC16);
        const auto get_plate_data =
            reinterpret_cast<uintptr_t (VISE_GAME_CALL *)(void*)>(base + kRvaGetPlateData);
        const auto get_plate_text =
            reinterpret_cast<const char* (VISE_GAME_CALL *)(void*)>(base + kRvaGetPlateText);

        const uintptr_t veh_ptr = resolve_veh(&veh_copy);
        uint32_t ecs_handle = 0u;
        if (veh_ptr == 0u || !safe_read_cached(veh_ptr + 0x9Cu, ecs_handle, g_plate_regions.vehicle) ||
            ecs_handle == 0u) {
            return false;
        }
        const uintptr_t c16 = get_c16(ecs_handle);
        uintptr_t tagged_owner = 0u;
        if (c16 == 0u || !safe_read_cached(c16 + 0x08u, tagged_owner, g_plate_regions.visual) ||
            tagged_owner == 0u) {
            return false;
        }
        const uintptr_t plate_data = get_plate_data(reinterpret_cast<void*>(tagged_owner));
        if (plate_data == 0u || !is_readable_region_cached(plate_data, 0x90u, g_plate_regions.plate)) {
            return false;
        }
        const char* decoded = get_plate_text(reinterpret_cast<void*>(plate_data));
        if (decoded == nullptr ||
            !is_readable_region_cached(reinterpret_cast<uintptr_t>(decoded), 8u, g_plate_regions.text)) {
            return false;
        }
        for (size_t i = 0u; i < kMaxPlateTextLen; ++i) {
            const char c = decoded[i];
            if (c == '\0') {
                break;
            }
            out_buf[i] = c;
        }
        out_buf[kMaxPlateTextLen] = '\0';
        return true;
#if defined(_MSC_VER)
    } __except (EXCEPTION_EXECUTE_HANDLER) {
        g_plate_regions.clear();
        std::memset(out_buf, 0, 9u);
        return false;
    }
#elif !defined(_WIN32)
    }, [&]() noexcept {
        g_plate_regions.clear();
        std::memset(out_buf, 0, 9u);
        return false;
    });
#endif
}

bool seh_set_vehicle_plate_text(uintptr_t base,
                                vise::NativeHandle vehicle,
                                const char* sanitized_text,
                                char out_decoded[9]) noexcept {
    std::memset(out_decoded, 0, 9u);
    alignas(16) vise::NativeHandle veh_copy = vehicle;
#if defined(_MSC_VER)
    __try {
#elif !defined(_WIN32)
    return platform::guarded<bool>([&]() noexcept -> bool {
#endif
        const auto resolve_veh =
            reinterpret_cast<uintptr_t (VISE_GAME_CALL *)(const vise::NativeHandle*)>(base + kRvaVehicleResolve);
        const auto get_c16 =
            reinterpret_cast<uintptr_t (VISE_GAME_CALL *)(uint32_t)>(base + kRvaVehicleVisualC16);
        const auto get_plate_data =
            reinterpret_cast<uintptr_t (VISE_GAME_CALL *)(void*)>(base + kRvaGetPlateData);
        const auto set_plate_text =
            reinterpret_cast<int (VISE_GAME_CALL *)(void*, const char*, int, int)>(base + kRvaSetPlateText);
        const auto apply_plate_shader =
            reinterpret_cast<void (VISE_GAME_CALL *)(void*, void*)>(base + kRvaApplyPlateShader);
        const auto get_mod_comp =
            reinterpret_cast<uintptr_t (VISE_GAME_CALL *)(uint32_t)>(base + kRvaVehicleModCompC1E);
        const auto get_plate_text =
            reinterpret_cast<const char* (VISE_GAME_CALL *)(void*)>(base + kRvaGetPlateText);

        const uintptr_t veh_ptr = resolve_veh(&veh_copy);
        uint32_t ecs_handle = 0u;
        if (veh_ptr == 0u || !safe_read(veh_ptr + 0x9Cu, ecs_handle) || ecs_handle == 0u) {
            return false;
        }
        const uintptr_t c16 = get_c16(ecs_handle);
        uintptr_t tagged_owner = 0u;
        if (c16 == 0u || !safe_read(c16 + 0x08u, tagged_owner) || tagged_owner == 0u) {
            return false;
        }
        const uintptr_t plate_data = get_plate_data(reinterpret_cast<void*>(tagged_owner));
        if (plate_data == 0u || !is_readable_region(plate_data, 0x90u)) {
            return false;
        }

        // Encode ASCII -> font glyphs (centered in 8 chars) and upload to vehicle plate shaders.
        (void)set_plate_text(reinterpret_cast<void*>(plate_data), sanitized_text, 0,
                             static_cast<int>(kMaxPlateTextLen));
        apply_plate_shader(reinterpret_cast<void*>(tagged_owner), reinterpret_cast<void*>(plate_data));

        // Decode back from CPlateData and mirror 8 bytes into CVehicleModComponent + 0x508.
        const char* decoded = get_plate_text(reinterpret_cast<void*>(plate_data));
        if (decoded != nullptr && is_readable_region(reinterpret_cast<uintptr_t>(decoded), 8u)) {
            std::memcpy(out_decoded, decoded, kMaxPlateTextLen);
            out_decoded[kMaxPlateTextLen] = '\0';
            const uintptr_t mod_comp = get_mod_comp(ecs_handle);
            if (mod_comp != 0u && safe_write_bytes(mod_comp + 0x508u, decoded, kMaxPlateTextLen)) {
                uint8_t dirty_flags = 0u;
                if (safe_read(mod_comp + 0x510u, dirty_flags)) {
                    (void)safe_write(mod_comp + 0x510u, static_cast<uint8_t>(dirty_flags | 1u));
                }
            }
        }
        return true;
#if defined(_MSC_VER)
    } __except (EXCEPTION_EXECUTE_HANDLER) {
        std::memset(out_decoded, 0, 9u);
        return false;
    }
#elif !defined(_WIN32)
    }, [&]() noexcept {
        std::memset(out_decoded, 0, 9u);
        return false;
    });
#endif
}

bool read_raw_vehicle_pool(uintptr_t base, RawVehiclePool& out) noexcept {
    uintptr_t pool_ptr = 0u;
    if (!safe_read(base + kRvaVehiclePoolPtr, pool_ptr) || pool_ptr == 0u) {
        return false;
    }
    if (!safe_read(pool_ptr, out)) {
        return false;
    }
    return out.storage != 0u && out.slots != 0u && out.stride == 0x100u &&
           out.capacity > 0u && out.capacity <= 16384u && out.mask == 0x1FFFFu;
}

bool read_raw_ped_pool(uintptr_t base, RawVehiclePool& out) noexcept {
    uintptr_t pool_ptr = 0u;
    if (!safe_read(base + kRvaPedPoolPtr, pool_ptr) || pool_ptr < 0x10000u) {
        return false;
    }
    if (!safe_read(pool_ptr, out)) {
        return false;
    }
    return out.storage >= 0x10000u && out.slots >= 0x10000u &&
           out.stride >= 0x40u && out.stride <= 0x4000u &&
           out.capacity > 0u && out.capacity <= 16384u && out.mask != 0u;
}

bool read_raw_object_pool(uintptr_t base, RawVehiclePool& out) noexcept {
    uintptr_t pool_ptr = 0u;
    if (!safe_read(base + kRvaObjectPoolPtr, pool_ptr) || pool_ptr < 0x10000u) {
        return false;
    }
    if (!safe_read(pool_ptr, out)) {
        return false;
    }
    return out.storage >= 0x10000u && out.slots >= 0x10000u &&
           out.stride >= 0x40u && out.stride <= 0x4000u &&
           out.capacity > 0u && out.capacity <= 65536u && out.mask != 0u;
}

uintptr_t read_tls_block(int32_t slot) noexcept {
    if (slot < 0 || slot >= 128) {
        return 0u;
    }
#if defined(_MSC_VER) && defined(_M_X64)
    const uintptr_t tls_array = static_cast<uintptr_t>(__readgsqword(0x58));
    if (tls_array < 0x10000u) {
        return 0u;
    }
    uintptr_t blk = 0u;
    if (!safe_read(tls_array + static_cast<uintptr_t>(slot) * sizeof(uintptr_t), blk) || blk < 0x10000u) {
        return 0u;
    }
    return blk;
#elif !defined(_WIN32) && defined(__x86_64__)
    // The host knows the title's one TLS block; off a title thread there is none and this returns 0.
    const uintptr_t blk = platform::title_tls_block();
    return blk < 0x10000u ? 0u : blk;
#else
    return 0u;
#endif
}

// Slot named by a host rewrite of pin_task+0xDC, keyed by image base.
// -1 means this base was probed and the load is not a redirect thunk.
std::atomic<int32_t> g_redirected_tls_slot{-1};
std::atomic<uintptr_t> g_redirected_tls_base{0};

// Hosts that map the title as a library rewrite `mov rax, gs:[0x58]` at
// pin_task+0xDC into `call thunk; nop4` and zero the PE `_tls_index`. The thunk
// (`mov rax, gs:[0x58]; lea rax, [rax + slot*8]; ret`) is the only place the
// real slot is still written. Cached per base; a different base drops the cache
// and probes again. A failed read is not cached, so a base that is not mapped
// yet is tried again on the next call.
int32_t probe_redirected_tls_slot(uintptr_t base) noexcept {
    if (base == 0u) {
        return -1;
    }
    const uintptr_t cached_base = g_redirected_tls_base.load(std::memory_order_acquire);
    if (cached_base == base) {
        return g_redirected_tls_slot.load(std::memory_order_acquire);
    }
    if (cached_base != 0u) {
        g_redirected_tls_slot.store(-1, std::memory_order_relaxed);
        g_redirected_tls_base.store(0u, std::memory_order_release);
    }

    std::array<uint8_t, tls_decode::kTitleTlsLoadSize> load{};
    const uintptr_t at = base + kRvaTaskPin +
                         static_cast<uintptr_t>(tls_decode::kPinTaskOwnerTlsLoadOffset);
    if (!safe_read_bytes(at, load.data(), load.size())) {
        return -1;
    }

    uintptr_t thunk = 0u;
    int32_t slot = -1;
    if (tls_decode::decode_title_tls_load(load.data(), at, thunk) == 1) {
        std::array<uint8_t, tls_decode::kTitleTlsThunkSize> code{};
        if (!safe_read_bytes(thunk, code.data(), code.size())) {
            return -1;
        }
        slot = tls_decode::decode_title_tls_thunk(code.data());
    }

    // Slot is published before the base, so a reader that observes this base
    // also observes the slot that belongs to it.
    g_redirected_tls_slot.store(slot, std::memory_order_relaxed);
    g_redirected_tls_base.store(base, std::memory_order_release);
    return slot;
}

int32_t title_tls_slot(uintptr_t base) noexcept {
    if (const int32_t redirected = probe_redirected_tls_slot(base); redirected >= 0) {
        return redirected;
    }
    constexpr uintptr_t index_rva = 0x06E08B2Cu; // Scarlett 1.0.2.1 PE _tls_index
    uint32_t slot = 0u;
    if (base == 0u || !safe_read(base + index_rva, slot) || slot >= 128u) {
        return -1;
    }
    return static_cast<int32_t>(slot);
}

uintptr_t seh_call_program_getter(uintptr_t fn_addr, uintptr_t ctx) noexcept {
#if defined(_MSC_VER)
    __try {
#elif !defined(_WIN32)
    return platform::guarded<uintptr_t>([&]() noexcept -> uintptr_t {
#endif
        const auto fn = reinterpret_cast<uintptr_t (VISE_GAME_CALL *)(uintptr_t)>(fn_addr);
        return fn(ctx);
#if defined(_MSC_VER)
    } __except (EXCEPTION_EXECUTE_HANDLER) {
        return 0u;
    }
#elif !defined(_WIN32)
    }, []() noexcept -> uintptr_t { return 0u; });
#endif
}

bool seh_pin_task(uintptr_t base, uint64_t holder[4], uintptr_t task) noexcept {
    if (holder == nullptr || holder[0] != 0u) {
        return false;
    }
    std::memset(holder, 0, sizeof(uint64_t) * 4u);
#if defined(_MSC_VER)
    __try {
#elif !defined(_WIN32)
    return platform::guarded<bool>([&]() noexcept -> bool {
#endif
        const auto pin_fn = reinterpret_cast<void (VISE_GAME_CALL *)(void*, void*)>(base + kRvaTaskPin);
        pin_fn(holder, reinterpret_cast<void*>(task));
        return true;
#if defined(_MSC_VER)
    } __except (EXCEPTION_EXECUTE_HANDLER) {
        std::memset(holder, 0, sizeof(uint64_t) * 4u);
        return false;
    }
#elif !defined(_WIN32)
    }, [&]() noexcept {
        std::memset(holder, 0, sizeof(uint64_t) * 4u);
        return false;
    });
#endif
}

bool seh_unpin_task(uintptr_t base, uint64_t holder[4]) noexcept {
#if defined(_MSC_VER)
    __try {
#elif !defined(_WIN32)
    return platform::guarded<bool>([&]() noexcept -> bool {
#endif
        const auto unpin_fn = reinterpret_cast<void (VISE_GAME_CALL *)(void*, void*)>(base + kRvaTaskUnpin);
        unpin_fn(holder, nullptr);
        std::memset(holder, 0, sizeof(uint64_t) * 4u);
        return true;
#if defined(_MSC_VER)
    } __except (EXCEPTION_EXECUTE_HANDLER) {
        return false;
    }
#elif !defined(_WIN32)
    }, []() noexcept { return false; });
#endif
}

bool seh_write_u64(uintptr_t addr, uint64_t value) noexcept {
    if (addr < 0x10000u) {
        return false;
    }
#if !defined(_WIN32)
    // PengVIn's write fails cleanly where the SEH write below would fault.
    return platform::write(addr, &value, sizeof(value));
#else
#if defined(_MSC_VER)
    __try {
#endif
        *reinterpret_cast<uint64_t*>(addr) = value;
        return true;
#if defined(_MSC_VER)
    } __except (EXCEPTION_EXECUTE_HANDLER) {
        return false;
    }
#endif
#endif
}

uintptr_t script_program_getter(uintptr_t base, uintptr_t ctx) noexcept {
    constexpr uintptr_t getter_end = 0x20u + sizeof(uintptr_t);
    uintptr_t vtbl = 0u;
    uintptr_t getter = 0u;
    if (!safe_read(ctx, vtbl) || vtbl < base || !game_image().contains(vtbl - base, getter_end) ||
        !safe_read(vtbl + 0x20u, getter) || getter < base ||
        !is_exec_rva(getter - base)) {
        return 0u;
    }

    // The title walks frames backward in 0x38-byte steps to find the program.
    constexpr uintptr_t stride = 0x38u;
    std::array<uintptr_t, 2> frames{};
    if (!safe_read(ctx + 0x40u, frames) || frames[1] < frames[0]) {
        return 0u;
    }
    const uintptr_t span = frames[1] - frames[0];
    if (frames[0] % alignof(uintptr_t) != 0u || span > 64u * 0x1000u ||
        span % stride != 0u || !is_readable_region(frames[0], span + stride)) {
        return 0u;
    }
    return getter;
}

uintptr_t program_via_tls_slot(uintptr_t base, int32_t slot) noexcept {
    const uintptr_t blk = read_tls_block(slot);
    if (blk == 0u) {
        return 0u;
    }
    uintptr_t ctx = 0u;
    if (!safe_read(blk + 0x1478u, ctx) || ctx < 0x10000u) {
        return 0u;
    }
    const uintptr_t getter = script_program_getter(base, ctx);
    if (getter == 0u) {
        return 0u;
    }
    const uintptr_t prog = seh_call_program_getter(getter, ctx);
    if (!is_canonical_user_ptr(prog)) {
        return 0u;
    }
    uint32_t count = 0u;
    uintptr_t tab = 0u;
    if (!safe_read(prog + 0x144u, count) || count == 0u || count > 64u ||
        !safe_read(prog + 0x148u, tab) || tab < 0x10000u ||
        !is_readable_region(tab, 24u)) {
        return 0u;
    }
    return prog;
}

uintptr_t find_current_script_program(uintptr_t base, int32_t& out_slot) noexcept {
    out_slot = -1;
    const int32_t slot = title_tls_slot(base);
    const uintptr_t prog = program_via_tls_slot(base, slot);
    if (prog != 0u) {
        out_slot = slot;
    }
    return prog;
}

uintptr_t resolve_strong_handle(int32_t preferred_slot, uint32_t handle) noexcept {
    if (handle == 0u) {
        return 0u;
    }
    int32_t slot = preferred_slot;
    if (slot < 0 || slot >= 128) {
        slot = title_tls_slot(game_image_base());
    }
    const uintptr_t blk = read_tls_block(slot);
    if (blk == 0u) {
        return 0u;
    }
    uintptr_t heap = 0u;
    if (!safe_read(blk + 0x1470u, heap) || heap < 0x10000u) {
        return 0u;
    }
    uintptr_t slots = 0u;
    uint32_t stride = 0u;
    if (!safe_read(heap + 0x1610u, slots) || slots < 0x10000u ||
        !safe_read(heap + 0x161Cu, stride) || stride < sizeof(uint64_t) || stride > 0x1000u) {
        return 0u;
    }
    const uintptr_t entry_addr =
        slots + static_cast<uintptr_t>((handle >> 4u) & 0xFFFFFFu) * static_cast<uintptr_t>(stride);
    uint64_t tagged_ptr = 0u;
    if (!safe_read(entry_addr, tagged_ptr)) {
        return 0u;
    }
    return static_cast<uintptr_t>(tagged_ptr & 0x00FFFFFFFFFFFFFFULL);
}

// Wardrobe inventory record (INVENTORY_GET_INVENTORY_ITEM / INVENTORY_GET_ITEM_CHILD).
struct alignas(16) WardrobeInvRecord {
    uint8_t b[128]{};

    [[nodiscard]] const uint64_t* guid() const noexcept {
        return reinterpret_cast<const uint64_t*>(b);
    }
    [[nodiscard]] uint32_t u32(size_t offset) const noexcept {
        uint32_t v = 0u;
        std::memcpy(&v, b + offset, sizeof(v));
        return v;
    }
    [[nodiscard]] uint32_t item() const noexcept { return u32(0x10u); }
    [[nodiscard]] uint32_t slot() const noexcept { return u32(0x24u); }
    [[nodiscard]] bool worn() const noexcept { return b[0x28u] != 0u; }
    [[nodiscard]] uint32_t child_count() const noexcept { return u32(0x38u); }
    [[nodiscard]] bool has_parent() const noexcept {
        return (u32(0x14u) | u32(0x18u) | u32(0x1Cu) | u32(0x20u)) != 0u;
    }
};

constexpr uint32_t kWardrobeCharacterItem = 0x4F31C2D3u;
constexpr uint32_t kWardrobeContainerItem = 0x350BCC77u;
constexpr uint32_t kWardrobeContainerSlot = 0x3DABBFA7u;
using wardrobe_logic::kWardrobeBodyMaleItem;
using wardrobe_logic::kWardrobeBodyFemaleItem;

bool inv_get_record(const natives::Invoker& inv,
                    int32_t inv_id,
                    const uint64_t* guid,
                    WardrobeInvRecord& out_rec) noexcept {
    out_rec = {};
    return inv.call<bool>(natives::hash::INVENTORY_GET_INVENTORY_ITEM,
                          inv_id,
                          guid,
                          out_rec.b,
                          false);
}

bool inv_get_child(const natives::Invoker& inv,
                   int32_t inv_id,
                   const uint64_t* guid,
                   int32_t index,
                   WardrobeInvRecord& out_rec) noexcept {
    out_rec = {};
    return inv.call<bool>(natives::hash::INVENTORY_GET_ITEM_CHILD,
                          inv_id,
                          guid,
                          index,
                          out_rec.b);
}

const char* lookup_best_ped_name(uint64_t hash64) noexcept {
    const char* verified = lookup_known_ped_name(hash64);
    if (verified != nullptr && verified[0] != '\0') {
        return verified;
    }
    return ped_catalog::lookup_ped_catalog_name(hash64);
}

struct RawOutfitCatalog {
    uintptr_t vtable;         // +0x00
    uint32_t  capacity;       // +0x08
    uint32_t  count;          // +0x0C
    uintptr_t dense_array;    // +0x10
    uint32_t  swiss_groups_n; // +0x18
    uint32_t  pad1c;          // +0x1C
    uintptr_t swiss_groups;   // +0x20
    uint8_t   is_ready;       // +0x28
    uint8_t   pad29[7];       // +0x29
};
static_assert(sizeof(RawOutfitCatalog) == 0x30u);
static_assert(offsetof(RawOutfitCatalog, dense_array) == 0x10u);
static_assert(offsetof(RawOutfitCatalog, swiss_groups_n) == 0x18u);
static_assert(offsetof(RawOutfitCatalog, swiss_groups) == 0x20u);
static_assert(offsetof(RawOutfitCatalog, is_ready) == 0x28u);

bool finite_vec3(vise::Vec3 v) noexcept {
    return std::isfinite(v.x) && std::isfinite(v.y) && std::isfinite(v.z);
}

} // namespace

void set_host_target_image(uintptr_t base, uint64_t image_size, uint32_t coff_timestamp) noexcept {
    g_image.set_host(base, image_size, coff_timestamp);
}

void clear_host_target_image() noexcept {
    g_image.set_host(0u, 0u, 0u);
}

uintptr_t game_image_base() noexcept {
    return game_image().base;
}

bool is_exec_rva(uintptr_t rva) noexcept {
    const auto image = game_image();
    if (!image.contains(rva)) {
        return false;
    }
    const uintptr_t base = image.base;
    const uintptr_t addr = base + rva;
    static std::atomic<uintptr_t> s_exec_base{0u};
    static std::atomic<uintptr_t> s_exec_end{0u};
    const uintptr_t eb = s_exec_base.load(std::memory_order_acquire);
    const uintptr_t ee = s_exec_end.load(std::memory_order_relaxed);
    if (eb != 0u && addr >= eb && addr < ee) {
        return true;
    }
#ifndef _WIN32
    if (!platform::has_virtual_query()) {
        // PengVIn before ABI 1.6 has no page-protection query: take the executable flag from
        // the image's own section table, and confirm the byte is mapped.
        uintptr_t sec_start = 0u;
        uintptr_t sec_end = 0u;
        const bool ok = pe_exec_section_for(base, rva, sec_start, sec_end) && platform::readable(addr, 1u);
        if (ok && sec_end - sec_start >= 0x100000u) {
            s_exec_end.store(sec_end, std::memory_order_relaxed);
            s_exec_base.store(sec_start, std::memory_order_release);
        }
        return ok;
    }
#endif
    MEMORY_BASIC_INFORMATION mbi{};
    if (!VirtualQuery(reinterpret_cast<const void*>(addr), &mbi, sizeof(mbi))) {
        return false;
    }
    constexpr DWORD kExecMask =
        PAGE_EXECUTE | PAGE_EXECUTE_READ | PAGE_EXECUTE_READWRITE | PAGE_EXECUTE_WRITECOPY;
    const bool ok = mbi.State == MEM_COMMIT &&
                    (mbi.Protect & (PAGE_GUARD | PAGE_NOACCESS)) == 0u &&
                    (mbi.Protect & kExecMask) != 0u;
    if (ok && mbi.RegionSize >= 0x100000u) {
        const uintptr_t rb = reinterpret_cast<uintptr_t>(mbi.BaseAddress);
        s_exec_end.store(rb + mbi.RegionSize, std::memory_order_relaxed);
        s_exec_base.store(rb, std::memory_order_release);
    }
    return ok;
}

// ---------------------------------------------------------------------------
// Player Currency Buckets (Wallet / Bank / Stash)
// ---------------------------------------------------------------------------

bool read_cash_bucket(CashBucket bucket, int64_t& out_amount) noexcept {
    out_amount = 0;
    const uintptr_t base = game_image_base();
    if (base == 0u ||
        !is_exec_rva(kRvaLocalPlayerInventory) ||
        !is_exec_rva(kRvaItemDefLookup) ||
        !is_exec_rva(kRvaInventoryForEach) ||
        !is_exec_rva(kRvaInventoryFindFirst)) {
        return false;
    }
    InventoryItemLayout* item = nullptr;
    if (!seh_find_cash_item(base, cash_bucket_pathset_hash(bucket), &item) || item == nullptr) {
        return false;
    }
    const uintptr_t qty_addr =
        reinterpret_cast<uintptr_t>(item) + offsetof(InventoryItemLayout, quantity);
    return safe_read(qty_addr, out_amount);
}

bool read_cash_bucket_native(const natives::Invoker& inv,
                             vise::NativeHandle ped,
                             CashBucket bucket,
                             int64_t& out_amount) noexcept {
    out_amount = 0;
    if (!inv.ready() || !ped.valid()) {
        return false;
    }
    const int32_t inv_id = inv.call<int32_t>(natives::hash::INVENTORY_GET_INVENTORY_ID_FROM_PED, ped);
    if (inv_id == -1 || inv_id == 0) {
        return false;
    }
    vise::NativeCall nc{};
    nc.push_i32(inv_id);
    nc.push_u32(kCurrencyCashHash);
    nc.push_u32(cash_bucket_pathset_hash(bucket));
    if (!inv.call_raw(natives::hash::INVENTORY_GET_ITEM_QUANTITY_IN_PATHSET, nc)) {
        return false;
    }
    out_amount = static_cast<int64_t>(nc.return_u64());
    return true;
}

bool set_cash_bucket(CashBucket bucket, int64_t new_amount, int64_t& out_actual) noexcept {
    out_actual = 0;
    const uintptr_t base = game_image_base();
    if (base == 0u ||
        !is_exec_rva(kRvaLocalPlayerInventory) ||
        !is_exec_rva(kRvaItemDefLookup) ||
        !is_exec_rva(kRvaInventoryForEach) ||
        !is_exec_rva(kRvaInventoryFindFirst)) {
        return false;
    }
    InventoryItemLayout* item = nullptr;
    if (!seh_find_cash_item(base, cash_bucket_pathset_hash(bucket), &item) || item == nullptr) {
        return false;
    }
    const int64_t clamped = std::clamp<int64_t>(new_amount, 0, kMaxCashBalance);
    const uintptr_t qty_addr =
        reinterpret_cast<uintptr_t>(item) + offsetof(InventoryItemLayout, quantity);
    if (!safe_write(qty_addr, clamped)) {
        return false;
    }
    return safe_read(qty_addr, out_actual) && out_actual == clamped;
}

bool add_cash_bucket(CashBucket bucket, int64_t delta, int64_t& out_actual) noexcept {
    int64_t current = 0;
    if (!read_cash_bucket(bucket, current)) {
        return false;
    }
    const int64_t clamped_current = std::clamp<int64_t>(current, 0, kMaxCashBalance);
    int64_t target = 0;
    if (delta > 0 && clamped_current > kMaxCashBalance - delta) {
        target = kMaxCashBalance;
    } else if (delta < 0 && clamped_current < -delta) {
        target = 0;
    } else {
        target = std::clamp<int64_t>(clamped_current + delta, 0, kMaxCashBalance);
    }
    return set_cash_bucket(bucket, target, out_actual);
}

bool read_wallet_cash(int64_t& out_amount) noexcept {
    return read_cash_bucket(CashBucket::Wallet, out_amount);
}

bool set_wallet_cash(int64_t new_amount, int64_t& out_actual) noexcept {
    return set_cash_bucket(CashBucket::Wallet, new_amount, out_actual);
}

bool add_wallet_cash(int64_t delta, int64_t& out_actual) noexcept {
    return add_cash_bucket(CashBucket::Wallet, delta, out_actual);
}

namespace {

// Verified 1.0.2.1 BuckMe bank deposit transaction pipeline (MIT credit: ACDevkit/Kerosene src/wallet.cpp).
constexpr uintptr_t kRvaBankInvReady       = 0x00129270u;
constexpr uintptr_t kRvaBankNewTransaction = 0x02EC2410u;
constexpr uintptr_t kRvaBankFindSlots      = 0x008F8C70u;
constexpr uintptr_t kRvaBankMakeChange     = 0x02EBA520u;
constexpr uintptr_t kRvaBankAddChange      = 0x015A4F20u;
constexpr uintptr_t kRvaBankFreeChange     = 0x00BFE920u;
constexpr uintptr_t kRvaBankCommit         = 0x00DAABA0u;
constexpr uintptr_t kRvaBankFree           = 0x04D9C130u;
constexpr uintptr_t kRvaBankNoItemId       = 0x0ABB6900u;
constexpr uintptr_t kBankInvQueryOffset    = 0x198u;
constexpr uintptr_t kBankTxChangesOffset   = 0x16Cu;
constexpr uint32_t  kBankPayReasonHash     = 0xBC9403C8u;
constexpr uint32_t  kBankSlotEntrySize     = 0x38u;

struct alignas(16) BankSlotList {
    uint32_t capacity;
    uint32_t count;
    uint8_t* data;
    uint8_t own[4u * kBankSlotEntrySize];
};
static_assert(offsetof(BankSlotList, data) == 0x08u && offsetof(BankSlotList, own) == 0x10u,
              "BankSlotList layout mismatch");

struct BankPrologueSig {
    uintptr_t rva;
    uint8_t bytes[12];
};

constexpr BankPrologueSig kBankTxPrologues[] = {
    {kRvaBankInvReady,       {0x48u, 0x89u, 0xD0u, 0x48u, 0x85u, 0xD2u, 0x74u, 0x0Au, 0x89u, 0xCAu, 0x48u, 0x89u}},
    {kRvaItemDefLookup,      {0x56u, 0x48u, 0x8Bu, 0x05u, 0x58u, 0xE8u, 0x87u, 0x07u, 0x48u, 0x85u, 0xC0u, 0x74u}},
    {kRvaBankNewTransaction, {0x48u, 0x83u, 0xECu, 0x28u, 0x89u, 0xD0u, 0x48u, 0x8Du, 0x54u, 0x24u, 0x27u, 0x44u}},
    {kRvaBankFindSlots,      {0x41u, 0x57u, 0x41u, 0x56u, 0x41u, 0x54u, 0x56u, 0x57u, 0x55u, 0x53u, 0x48u, 0x81u}},
    {kRvaBankMakeChange,     {0x41u, 0x57u, 0x41u, 0x56u, 0x56u, 0x57u, 0x55u, 0x53u, 0x48u, 0x81u, 0xECu, 0x48u}},
    {kRvaBankAddChange,      {0x41u, 0x56u, 0x56u, 0x57u, 0x53u, 0x48u, 0x81u, 0xECu, 0x18u, 0x02u, 0x00u, 0x00u}},
    {kRvaBankFreeChange,     {0x41u, 0x57u, 0x41u, 0x56u, 0x56u, 0x57u, 0x53u, 0x48u, 0x83u, 0xECu, 0x20u, 0x48u}},
    {kRvaBankCommit,         {0x56u, 0x57u, 0x53u, 0x48u, 0x83u, 0xECu, 0x20u, 0x48u, 0x89u, 0xD6u, 0x49u, 0x8Bu}},
    {kRvaBankFree,           {0xE9u, 0x1Bu, 0x00u, 0x00u, 0x00u, 0xCCu, 0xCCu, 0xCCu, 0xCCu, 0xCCu, 0xCCu, 0xCCu}},
};

std::atomic<int> g_bank_tx_support_state{0}; // 0 unchecked, 1 supported, -1 unsupported
std::atomic<bool> g_bank_tx_faulted{false};

bool bank_tx_supported(uintptr_t base) noexcept {
    const int cached = g_bank_tx_support_state.load(std::memory_order_acquire);
    if (cached != 0) {
        return cached > 0;
    }
    if (base == 0u || !is_exec_rva(kRvaLocalPlayerInventory)) {
        g_bank_tx_support_state.store(-1, std::memory_order_release);
        return false;
    }
    for (const auto& sig : kBankTxPrologues) {
        uint8_t actual[12]{};
        if (!is_exec_rva(sig.rva) ||
            !safe_read_bytes(base + sig.rva, actual, sizeof(actual)) ||
            std::memcmp(actual, sig.bytes, sizeof(actual)) != 0) {
            g_bank_tx_support_state.store(-1, std::memory_order_release);
            return false;
        }
    }
    if (!is_readable_region(base + kRvaWeaponInvalidTx, sizeof(uint32_t)) ||
        !is_readable_region(base + kRvaBankNoItemId, 16u)) {
        g_bank_tx_support_state.store(-1, std::memory_order_release);
        return false;
    }
    g_bank_tx_support_state.store(1, std::memory_order_release);
    return true;
}

// 0 submitted, 1 not ready, 2 refused, 3 faulted, 4 account full.
int seh_credit_bank_transaction(uintptr_t base, int64_t amount, int64_t* out_fits) noexcept {
    *out_fits = 0;
#if defined(_MSC_VER)
    __try {
#elif !defined(_WIN32)
    return platform::guarded<int>([&]() noexcept -> int {
#endif
        using GetLocalInvFn = uint64_t(VISE_GAME_CALL*)();
        using ReadyFn = uint32_t(VISE_GAME_CALL*)(uint32_t id, uint64_t storage);
        using ItemDefFn = void*(VISE_GAME_CALL*)(uint32_t hash);
        using NewTxFn = uint64_t(VISE_GAME_CALL*)(uint64_t query, uint32_t reason, uint8_t flags, uint32_t zero);
        using FindSlotsFn = uint8_t(VISE_GAME_CALL*)(uint64_t query, uint32_t item, int64_t amt,
                                                 BankSlotList* out, void* def, void* snapshot);
        using MakeChangeFn = void(VISE_GAME_CALL*)(void* change, uint32_t item, int64_t amt, const uint8_t* slot,
                                               uint32_t slot_id, uint8_t p5, uint32_t reason, const uint8_t* id,
                                               uint64_t p8, uint8_t p9);
        using AddChangeFn = void(VISE_GAME_CALL*)(uint64_t tx, void* change, uint8_t flags);
        using FreeChangeFn = void(VISE_GAME_CALL*)(void* change);
        using CommitFn = void(VISE_GAME_CALL*)(uint64_t query, uint32_t* tx_id, uint64_t* tx);
        using FreeFn = void(VISE_GAME_CALL*)(void* ptr);
        using DeleteTxFn = void(VISE_GAME_CALL*)(uint64_t tx, uint32_t free_it);

        const uint64_t inv = reinterpret_cast<GetLocalInvFn>(base + kRvaLocalPlayerInventory)();
        if (inv < 0x10000u) {
            return 1;
        }
        const uint32_t inv_id = *reinterpret_cast<const uint32_t*>(inv + 0x0Cu);
        const uint64_t storage = *reinterpret_cast<const uint64_t*>(inv + 0x10u);
        const uint64_t query = *reinterpret_cast<const uint64_t*>(inv + kBankInvQueryOffset);
        if (query < 0x10000u) {
            return 1;
        }
        if (reinterpret_cast<ReadyFn>(base + kRvaBankInvReady)(inv_id, storage) == 0u) {
            return 1;
        }
        void* const bank_def = reinterpret_cast<ItemDefFn>(base + kRvaItemDefLookup)(kPathsetPlayerCurrencyBank);
        if (!bank_def) {
            return 2;
        }

        const uint32_t none_tx = *reinterpret_cast<const uint32_t*>(base + kRvaWeaponInvalidTx);
        uint32_t tx_id = none_tx;
        uint64_t tx = reinterpret_cast<NewTxFn>(base + kRvaBankNewTransaction)(query, kBankPayReasonHash, 0u, 0u);
        if (tx < 0x10000u) {
            return 2;
        }

        BankSlotList slots{};
        slots.capacity = 4u;
        slots.count = 0u;
        slots.data = slots.own;
        const bool found = reinterpret_cast<FindSlotsFn>(base + kRvaBankFindSlots)(
            query, kCurrencyCashHash, amount, &slots, bank_def, nullptr) != 0u;

        for (uint32_t k = 0u; found && slots.data != nullptr && k < slots.count && k < 64u; ++k) {
            const uint8_t* slot = slots.data + static_cast<size_t>(k) * kBankSlotEntrySize;
            const uint32_t slot_id = *reinterpret_cast<const uint32_t*>(slot + 0x30u);
            const int64_t part = *reinterpret_cast<const int64_t*>(slot + 0x20u);
            const uint64_t key0 = *reinterpret_cast<const uint64_t*>(slot + 0x00u);
            const uint64_t key1 = *reinterpret_cast<const uint64_t*>(slot + 0x08u);
            if (slot_id == 0u || key0 == 0u || key1 == 0u || part <= 0) {
                continue;
            }
            alignas(16) uint8_t change[0x200]{};
            alignas(16) uint8_t inst_id[16]{};
            std::memcpy(inst_id, reinterpret_cast<const void*>(base + kRvaBankNoItemId), sizeof(inst_id));
            reinterpret_cast<MakeChangeFn>(base + kRvaBankMakeChange)(
                change, kCurrencyCashHash, part, slot, slot_id, 0u, kBankPayReasonHash, inst_id, 0u, 1u);
            reinterpret_cast<AddChangeFn>(base + kRvaBankAddChange)(tx, change, 0u);
            reinterpret_cast<FreeChangeFn>(base + kRvaBankFreeChange)(change);
            *out_fits += part;
        }

        if (*reinterpret_cast<const uint32_t*>(tx + kBankTxChangesOffset) != 0u) {
            reinterpret_cast<CommitFn>(base + kRvaBankCommit)(query, &tx_id, &tx);
        } else {
            (*reinterpret_cast<DeleteTxFn* const*>(tx))[3](tx, 1u);
        }

        if (slots.data != nullptr && slots.data != slots.own) {
            reinterpret_cast<FreeFn>(base + kRvaBankFree)(slots.data);
        }
        if (tx_id != none_tx) {
            return 0;
        }
        return (found && slots.count > 0u && *out_fits == 0) ? 4 : 2;
#if defined(_MSC_VER)
    } __except (EXCEPTION_EXECUTE_HANDLER) {
        *out_fits = 0;
        return 3;
    }
#elif !defined(_WIN32)
    }, [&]() noexcept {
        *out_fits = 0;
        return 3;
    });
#endif
}

} // namespace

BankCreditStatus credit_bank_transaction(int64_t amount, int64_t& out_fits) noexcept {
    out_fits = 0;
    if (amount < 1 || amount > kMaxCashBalance) {
        return BankCreditStatus::InvalidAmount;
    }
    if (g_bank_tx_faulted.load(std::memory_order_acquire)) {
        return BankCreditStatus::Faulted;
    }
    const uintptr_t base = game_image_base();
    if (!bank_tx_supported(base)) {
        return BankCreditStatus::Unsupported;
    }
    const int rc = seh_credit_bank_transaction(base, amount, &out_fits);
    switch (rc) {
        case 0: return BankCreditStatus::Submitted;
        case 1: return BankCreditStatus::NotReady;
        case 4: return BankCreditStatus::AccountFull;
        case 3:
            g_bank_tx_faulted.store(true, std::memory_order_release);
            return BankCreditStatus::Faulted;
        case 2:
        default:
            return BankCreditStatus::Refused;
    }
}

// ---------------------------------------------------------------------------
// Vehicle Spawner
// ---------------------------------------------------------------------------

static bool pool_entity_guid_ready_for_exists_cached(uintptr_t base,
                                                     uintptr_t entity_addr,
                                                     vise::NativeHandle guid,
                                                     uintptr_t slots_ptr,
                                                     size_t slot_index,
                                                     uint32_t expected_state,
                                                     ReadableRegionCache& storage_cache,
                                                     ReadableRegionCache& vtable_cache,
                                                     ReadableRegionCache& slots_cache) noexcept {
    // Reject unsettled all-ones guid lanes and uninitialized vtables before calling
    // DOES_ENTITY_EXIST (0x03C07510 jumps through 0xFFFFFFFFFFFFFFFF at 0x00437501
    // on half-built or recycling pool slots, e.g. during Sandbox Toys scans on VODKA).
    if (!guid.valid() || guid.lo == ~0ull || guid.hi == ~0ull ||
        static_cast<uint32_t>(guid.lo) == 0xFFFFFFFFu ||
        static_cast<uint32_t>(guid.lo >> 32u) == 0xFFFFFFFFu ||
        static_cast<uint32_t>(guid.hi) == 0xFFFFFFFFu ||
        static_cast<uint32_t>(guid.hi >> 32u) == 0xFFFFFFFFu) {
        return false;
    }
    if (seh_resolve_entity(base, kRvaEntityGuidLookup, guid) != entity_addr) {
        return false;
    }
    uintptr_t vtable = 0u;
    uintptr_t exists_method = 0u;
    uint32_t current_state = 0u;
    if (!safe_read_cached(entity_addr, vtable, storage_cache) || vtable < base ||
        !game_image().contains(vtable - base, 2u * sizeof(uintptr_t)) ||
        !safe_read_cached(vtable + sizeof(uintptr_t), exists_method, vtable_cache) || exists_method < base ||
        !is_exec_rva(exists_method - base) ||
        !safe_read_cached(slots_ptr + slot_index * sizeof(uint32_t), current_state, slots_cache) ||
        current_state != expected_state) {
        return false;
    }
    return true;
}

static bool pool_entity_guid_ready_for_exists(uintptr_t base,
                                              uintptr_t entity_addr,
                                              vise::NativeHandle guid,
                                              uintptr_t slots_ptr,
                                              size_t slot_index,
                                              uint32_t expected_state) noexcept {
    ReadableRegionCache storage_cache{};
    ReadableRegionCache vtable_cache{};
    ReadableRegionCache slots_cache{};
    return pool_entity_guid_ready_for_exists_cached(
        base, entity_addr, guid, slots_ptr, slot_index, expected_state,
        storage_cache, vtable_cache, slots_cache);
}

bool vehicle_spawner_ready() noexcept {
    const uintptr_t base = game_image_base();
    return base != 0u && is_exec_rva(kRvaVehicleCreateSubmit) && is_exec_rva(kRvaEntityToGuid);
}

bool snapshot_vehicle_pool(VehiclePoolSnapshot& out) noexcept {
    note_vehicle_pool_scan();
    out = {};
    const uintptr_t base = game_image_base();
    RawVehiclePool raw{};
    if (base == 0u || !read_raw_vehicle_pool(base, raw)) {
        return false;
    }
    out.storage = raw.storage;
    out.stride = raw.stride;
    out.capacity = raw.capacity;
    out.slots = raw.slots;
    out.mask = raw.mask;
    out.states.resize(raw.capacity);
    return safe_read_bytes(raw.slots, out.states.data(),
                           out.states.size() * sizeof(uint32_t));
}

bool submit_vehicle_create(uint64_t model_hash,
                           vise::Vec3 pos,
                           float heading_rad,
                           uint32_t& out_request_id,
                           int& out_status) noexcept {
    out_request_id = 0xFFFFFFFFu;
    out_status = -1;
    const uintptr_t base = game_image_base();
    if (base == 0u || !is_exec_rva(kRvaVehicleCreateSubmit) || model_hash == 0u) {
        return false;
    }

    VehicleCreateRequest req{};
    req.model = model_hash;
    req.region = -1;
    req.position = {pos.x, pos.y, pos.z, 0.0f};
    req.heading = heading_rad;
    req.flags[0x3Au - 0x38u] = 1u;
    req.flags[0x45u - 0x38u] = 1u;
    req.placement_radius = 3.0f;
    req.mod_capacity = 9u;
    req.mods = req.inline_mods;
    req.source_index = -1;

    out_request_id = seh_submit_vehicle_create(base, &req, &out_status);
    return out_status == 5 && out_request_id != 0xFFFFFFFFu;
}

int find_spawned_vehicle(const natives::Invoker& inv,
                         const VehiclePoolSnapshot& before,
                         uint64_t model_hash,
                         vise::Vec3 target_pos,
                         vise::NativeHandle& out_vehicle) noexcept {
    note_vehicle_pool_scan();
    out_vehicle = {};
    const uintptr_t base = game_image_base();
    RawVehiclePool raw{};
    if (base == 0u || !is_exec_rva(kRvaEntityToGuid) || !is_exec_rva(kRvaEntityGuidLookup) ||
        !read_raw_vehicle_pool(base, raw)) {
        return -1;
    }
    if (raw.storage != before.storage || raw.slots != before.slots ||
        raw.capacity != before.capacity || before.states.size() != raw.capacity) {
        return -1;
    }

    std::vector<uint32_t> after(raw.capacity);
    if (!safe_read_bytes(raw.slots, after.data(), after.size() * sizeof(uint32_t))) {
        return -1;
    }

    int matches = 0;
    for (size_t i = 0; i < after.size(); ++i) {
        if (after[i] == before.states[i] || (after[i] & raw.mask) == raw.mask) {
            continue;
        }
        const uintptr_t entity_addr = raw.storage + i * raw.stride;
        uint8_t ent_type = 0u;
        uintptr_t archetype = 0u;
        uint64_t ent_model = 0u;
        if (!safe_read(entity_addr + 0x30u, ent_type) || ent_type != 2u ||
            !safe_read(entity_addr + 0x20u, archetype) || archetype == 0u ||
            !safe_read(archetype + 0x60u, ent_model) || ent_model != model_hash) {
            continue;
        }

        const auto guid = seh_entity_to_guid(base, entity_addr);
        // Reject unsettled all-ones guid lanes before calling DOES_ENTITY_EXIST
        // (0x03C07510 jumps through 0xFFFFFFFFFFFFFFFF at 0x00437501 on half-built pool slots).
        const bool guid_sane = guid.valid() &&
            guid.lo != ~0ull && guid.hi != ~0ull &&
            static_cast<uint32_t>(guid.lo) != 0xFFFFFFFFu &&
            static_cast<uint32_t>(guid.lo >> 32u) != 0xFFFFFFFFu &&
            static_cast<uint32_t>(guid.hi) != 0xFFFFFFFFu &&
            static_cast<uint32_t>(guid.hi >> 32u) != 0xFFFFFFFFu;
        if (!guid_sane || seh_resolve_entity(base, kRvaEntityGuidLookup, guid) != entity_addr) {
            continue;
        }

        // A newly allocated slot can already have a GUID and model while the
        // virtual method that DOES_ENTITY_EXIST dispatches to is still unset.
        // Poll again once the GUID, slot generation, and dispatch target agree.
        uintptr_t vtable = 0u;
        uintptr_t exists_method = 0u;
        uint32_t current_state = 0u;
        if (!safe_read(entity_addr, vtable) || vtable < base ||
            !game_image().contains(vtable - base, 2u * sizeof(uintptr_t)) ||
            !safe_read(vtable + sizeof(uintptr_t), exists_method) || exists_method < base ||
            !is_exec_rva(exists_method - base) ||
            !safe_read(raw.slots + i * sizeof(uint32_t), current_state) || current_state != after[i] ||
            !inv.call<bool>(natives::hash::DOES_ENTITY_EXIST, guid)) {
            continue;
        }

        const auto pos = inv.call<vise::Vec3>(natives::hash::GET_ENTITY_COORDS, guid, true);
        if (!finite_vec3(pos)) {
            continue;
        }
        const float dist = std::hypot(pos.x - target_pos.x,
                                      pos.y - target_pos.y,
                                      pos.z - target_pos.z);
        if (dist > 25.0f) {
            continue;
        }

        out_vehicle = guid;
        if (++matches > 1) {
            return 2;
        }
    }
    return matches;
}

bool find_nearest_empty_vehicle(const natives::Invoker& inv,
                                vise::Vec3 player_pos,
                                float max_distance,
                                vise::NativeHandle& out_vehicle,
                                vise::NativeHandle tracked,
                                uint64_t tracked_model) noexcept {
    out_vehicle = {};
    if (!inv.ready() || !finite_vec3(player_pos) || !std::isfinite(max_distance) || max_distance <= 0.0f) {
        return false;
    }

    float best_dist = max_distance;
    bool found = false;
    // The pool can omit add-ons. Revalidate the handle returned by our
    // successful spawn before considering it alongside native search results.
    if (tracked_model != 0u && tracked.valid() &&
        inv.call<bool>(natives::hash::DOES_ENTITY_EXIST, tracked) &&
        inv.call<uint64_t>(natives::hash::GET_ENTITY_MODEL, tracked) == tracked_model) {
        const auto pos = inv.call<vise::Vec3>(natives::hash::GET_ENTITY_COORDS, tracked, true);
        if (finite_vec3(pos)) {
            const float dist = std::hypot(pos.x - player_pos.x,
                                          pos.y - player_pos.y,
                                          pos.z - player_pos.z);
            if (std::isfinite(dist) && dist <= best_dist) {
                bool occupied = false;
                for (int32_t seat = -1; seat <= 14; ++seat) {
                    if (inv.call<vise::NativeHandle>(natives::hash::GET_PED_IN_VEHICLE_SEAT, tracked, seat).valid()) {
                        occupied = true;
                        break;
                    }
                }
                if (!occupied) {
                    best_dist = dist;
                    out_vehicle = tracked;
                    found = true;
                }
            }
        }
    }

    const uintptr_t base = game_image_base();
    RawVehiclePool raw{};
    if (base == 0u || !is_exec_rva(kRvaEntityToGuid) || !read_raw_vehicle_pool(base, raw)) {
        return found;
    }

    std::vector<uint32_t> states(raw.capacity);
    if (!safe_read_bytes(raw.slots, states.data(), states.size() * sizeof(uint32_t))) {
        return found;
    }

    for (size_t i = 0; i < states.size(); ++i) {
        if ((states[i] & raw.mask) == raw.mask) {
            continue;
        }
        const uintptr_t entity_addr = raw.storage + i * raw.stride;
        uint8_t ent_type = 0u;
        if (!safe_read(entity_addr + 0x30u, ent_type) || ent_type != 2u) {
            continue;
        }

        const auto guid = seh_entity_to_guid(base, entity_addr);
        // Reject unsettled all-ones guid lanes before calling DOES_ENTITY_EXIST
        // (0x03C07510 jumps through 0xFFFFFFFFFFFFFFFF at 0x00437501 on half-built pool slots).
        const bool guid_sane = guid.valid() &&
            guid.lo != ~0ull && guid.hi != ~0ull &&
            static_cast<uint32_t>(guid.lo) != 0xFFFFFFFFu &&
            static_cast<uint32_t>(guid.lo >> 32u) != 0xFFFFFFFFu &&
            static_cast<uint32_t>(guid.hi) != 0xFFFFFFFFu &&
            static_cast<uint32_t>(guid.hi >> 32u) != 0xFFFFFFFFu;
        if (!guid_sane || !inv.call<bool>(natives::hash::DOES_ENTITY_EXIST, guid)) {
            continue;
        }

        const auto pos = inv.call<vise::Vec3>(natives::hash::GET_ENTITY_COORDS, guid, true);
        if (!finite_vec3(pos)) {
            continue;
        }
        const float dist = std::hypot(pos.x - player_pos.x,
                                      pos.y - player_pos.y,
                                      pos.z - player_pos.z);
        if (dist > best_dist) {
            continue;
        }

        uintptr_t archetype = 0u;
        uint64_t ent_model = 0u;
        if (!safe_read(entity_addr + 0x20u, archetype) || archetype == 0u ||
            !safe_read(archetype + 0x60u, ent_model) || ent_model == 0u ||
            !inv.call<bool>(natives::hash::IS_MODEL_VALID, ent_model) ||
            !inv.call<bool>(natives::hash::IS_MODEL_A_VEHICLE, ent_model)) {
            continue;
        }

        const auto driver = inv.call<vise::NativeHandle>(
            natives::hash::GET_PED_IN_VEHICLE_SEAT, guid, static_cast<int32_t>(-1));
        if (driver.valid()) {
            continue;
        }

        best_dist = dist;
        out_vehicle = guid;
        found = true;
    }
    return found;
}

std::vector<vise::NativeHandle> find_nearby_vehicles(const natives::Invoker& inv,
                                                     vise::Vec3 center,
                                                     float max_distance,
                                                     vise::NativeHandle exclude_vehicle,
                                                     size_t max_results) noexcept {
    note_vehicle_pool_scan();
    std::vector<vise::NativeHandle> out;
    if (!inv.ready() || max_results == 0u || !finite_vec3(center)) {
        return out;
    }
    const uintptr_t base = game_image_base();
    RawVehiclePool raw{};
    if (base == 0u || !is_exec_rva(kRvaEntityToGuid) || !read_raw_vehicle_pool(base, raw)) {
        return out;
    }

    try {
        std::vector<uint32_t> states(raw.capacity);
        if (!safe_read_bytes(raw.slots, states.data(), states.size() * sizeof(uint32_t))) {
            return out;
        }
        const float safe_max = (std::isfinite(max_distance) && max_distance > 0.5f) ? max_distance : 100.0f;

        ReadableRegionCache storage_cache{};
        ReadableRegionCache vtable_cache{};
        ReadableRegionCache slots_cache{};
        for (size_t i = 0u; i < states.size() && out.size() < max_results; ++i) {
            if ((states[i] & raw.mask) == raw.mask) {
                continue;
            }
            const uintptr_t entity_addr = raw.storage + i * raw.stride;
            uint8_t ent_type = 0u;
            if (!safe_read_cached(entity_addr + 0x30u, ent_type, storage_cache) || ent_type != 2u) {
                continue;
            }
            const auto guid = seh_entity_to_guid(base, entity_addr);
            if (!pool_entity_guid_ready_for_exists_cached(
                    base, entity_addr, guid, raw.slots, i, states[i],
                    storage_cache, vtable_cache, slots_cache)) {
                continue;
            }
            if (exclude_vehicle.valid() &&
                guid.lo == exclude_vehicle.lo && guid.hi == exclude_vehicle.hi) {
                continue;
            }
            if (!inv.call<bool>(natives::hash::DOES_ENTITY_EXIST, guid)) {
                continue;
            }
            const auto pos = inv.call<vise::Vec3>(natives::hash::GET_ENTITY_COORDS, guid, true);
            if (!finite_vec3(pos)) {
                continue;
            }
            const float dist = std::hypot(pos.x - center.x,
                                          pos.y - center.y,
                                          pos.z - center.z);
            if (!std::isfinite(dist) || dist > safe_max) {
                continue;
            }
            out.push_back(guid);
        }
    } catch (...) {
        out.clear();
    }
    return out;
}

bool scan_managed_entity_array(const uint64_t* raw_buf,
                               std::vector<vise::NativeHandle>& out,
                               size_t cap) noexcept {
    // RAGE 9 managed scrArray* layout (MIT credit: ACDevkit/Kerosene src/game.cpp):
    //   q[0..4] header, q[2] = element count, q[5 + i*2], q[6 + i*2] = 16-byte entity handles.
    if (raw_buf == nullptr || cap == 0u) {
        return false;
    }
    const uintptr_t arr = static_cast<uintptr_t>(raw_buf[0]);
    if (arr < 0x10000u || !is_readable_region(arr, 0x30u)) {
        return false;
    }
    uint64_t header[6]{};
    if (!safe_read_bytes(arr, header, sizeof(header))) {
        return false;
    }
    const uint64_t count = header[2];
    if (count > 512u) {
        return false;
    }
    if (count == 0u) {
        return true;
    }
    const size_t elem_bytes = static_cast<size_t>(count) * 16u;
    if (!is_readable_region(arr + 0x28u, elem_bytes)) {
        return false;
    }
    try {
        for (uint64_t i = 0u; i < count && out.size() < cap; ++i) {
            uint64_t pair[2]{};
            if (!safe_read_bytes(arr + 0x28u + static_cast<uintptr_t>(i) * 16u, pair, sizeof(pair))) {
                break;
            }
            const vise::NativeHandle h{pair[0], pair[1]};
            if (h.valid()) {
                out.push_back(h);
            }
        }
    } catch (...) {
        return false;
    }
    return true;
}

void unlock_and_clear_hotwire(const natives::Invoker& inv,
                              vise::NativeHandle vehicle) noexcept {
    if (!inv.ready() || !vehicle.valid()) {
        return;
    }
    inv.call<void>(natives::hash::SET_VEHICLE_DOORS_LOCKED, vehicle, static_cast<int32_t>(1));
    inv.call<void>(natives::hash::SET_VEHICLE_HOTWIRE_A, vehicle, false);
    inv.call<void>(natives::hash::SET_VEHICLE_HOTWIRE_B, vehicle, false);
}

int remove_vehicle_trackers(const natives::Invoker& inv,
                            vise::NativeHandle vehicle,
                            uint32_t* out_detected_hash) noexcept {
    if (out_detected_hash != nullptr) {
        *out_detected_hash = 0u;
    }
    if (!inv.ready() || !vehicle.valid()) {
        return 0;
    }
    if (!inv.call<bool>(natives::hash::DOES_ENTITY_EXIST, vehicle)) {
        return 0;
    }

    int detected_count = 0;
    try {
        std::vector<uint32_t> detected;
        detected.reserve(8u);
        auto push_unique = [](std::vector<uint32_t>& dst, uint32_t hash) {
            if (hash == 0u || hash == 0xFFFFFFFFu) {
                return;
            }
            if (std::find(dst.begin(), dst.end(), hash) == dst.end()) {
                dst.push_back(hash);
            }
        };

        const uint32_t slot_native = inv.call<uint32_t>(
            natives::hash::GET_CURRENT_MOD_ITEM_IN_SLOT, vehicle, kTrackerSlotHash);
        push_unique(detected, slot_native);

        uint32_t slot_ecs = 0u;
        if (read_vehicle_mod_part(vehicle, kTrackerSlotHash, slot_ecs)) {
            push_unique(detected, slot_ecs);
        }

        std::vector<uint32_t> installed;
        uint32_t plate_style = 0u;
        if (read_vehicle_mods(vehicle, installed, plate_style)) {
            for (const uint32_t hash : installed) {
                if (is_tracker_mod_hash(hash)) {
                    push_unique(detected, hash);
                }
            }
        }

        detected_count = static_cast<int>(detected.size());
        if (out_detected_hash != nullptr && !detected.empty()) {
            *out_detected_hash = detected.front();
        }

        std::vector<uint32_t> targets;
        targets.reserve(detected.size() + kTrackerModHashes.size() + 1u);
        for (const uint32_t hash : detected) {
            push_unique(targets, hash);
        }
        for (const uint32_t hash : kTrackerModHashes) {
            push_unique(targets, hash);
        }
        push_unique(targets, kTrackerSlotHash);

        for (const uint32_t hash : targets) {
            inv.call<void>(natives::hash::SET_VEHICLE_MOD_REMOVE, vehicle, hash);
        }
    } catch (...) {
        for (const uint32_t hash : kTrackerModHashes) {
            inv.call<void>(natives::hash::SET_VEHICLE_MOD_REMOVE, vehicle, hash);
        }
        inv.call<void>(natives::hash::SET_VEHICLE_MOD_REMOVE, vehicle, kTrackerSlotHash);
    }
    return detected_count;
}

void clear_vehicle_theft_and_alarm_state(const natives::Invoker& inv,
                                         vise::NativeHandle vehicle) noexcept {
    if (!inv.ready() || !vehicle.valid()) {
        return;
    }
    if (!inv.call<bool>(natives::hash::DOES_ENTITY_EXIST, vehicle)) {
        return;
    }
    inv.call<void>(natives::hash::SET_VEHICLE_HAS_BEEN_OWNED_BY_PLAYER, vehicle, true);
    inv.call<void>(natives::hash::SET_VEHICLE_IS_STOLEN, vehicle, false);
    inv.call<void>(natives::hash::SET_VEHICLE_IS_WANTED, vehicle, false);
    inv.call<void>(natives::hash::SET_VEHICLE_ALARM, vehicle, false);
    inv.call<void>(natives::hash::SET_VEHICLE_ALARM_TIME, vehicle, static_cast<int32_t>(0));
}

// ---------------------------------------------------------------------------
// Single-Weapon Acquisition
// ---------------------------------------------------------------------------

bool weapon_acquire_ready() noexcept {
    const uintptr_t base = game_image_base();
    return base != 0u &&
           is_exec_rva(kRvaPedResolve) &&
           is_exec_rva(kRvaInventoryById) &&
           is_exec_rva(kRvaWeaponTxSubmit);
}

bool submit_weapon_acquire(vise::NativeHandle ped,
                           uint32_t weapon_key,
                           uint32_t ammo_quantity) noexcept {
    const uintptr_t base = game_image_base();
    if (base == 0u || !ped.valid() || weapon_key == 0u || !weapon_acquire_ready()) {
        return false;
    }
    uint32_t invalid_tx = 0u;
    if (!safe_read(base + kRvaWeaponInvalidTx, invalid_tx)) {
        return false;
    }
    return seh_submit_weapon_acquire(base, ped, weapon_key, ammo_quantity, invalid_tx);
}

// ---------------------------------------------------------------------------
// Safe Entity Visibility (preserves neighboring component bit 0x02)
// ---------------------------------------------------------------------------

bool set_entity_visibility_safe(const natives::Invoker& inv,
                                vise::NativeHandle entity,
                                bool visible) noexcept {
    if (!inv.ready() || !entity.valid()) {
        return false;
    }
    if (!visible) {
        // Verified 1.0.2.1 free-roam invisibility (credited to joeplenty/menyoo-dx12):
        // SET_ENTITY_ALPHA(entity, 0, false) reliably hides both player peds and vehicles.
        inv.call<void>(natives::hash::SET_ENTITY_ALPHA, entity, static_cast<int32_t>(0), false);
    } else {
        inv.call<void>(natives::hash::RESET_ENTITY_ALPHA, entity);
        inv.call<void>(natives::hash::SET_ENTITY_VISIBLE, entity, true);
        inv.call<void>(natives::hash::SET_ENTITY_VISIBLE_REAL, entity, true, true);
    }
    return true;
}

bool apply_player_reset_flags(vise::NativeHandle ped, uint8_t flag_mask) noexcept {
    if (!ped.valid() || flag_mask == 0u) {
        return false;
    }
    constexpr uintptr_t kRvaGetPlayerInfoByEntId = 0x00D01E10u; // callee of 0x020A0320
    const uintptr_t base = game_image_base();
    if (base == 0u || !is_exec_rva(kRvaEntityResolve) || !is_exec_rva(kRvaGetPlayerInfoByEntId)) {
        return false;
    }
    struct ResetFlagRegions {
        uintptr_t base = 0u;
        ReadableRegionCache ent{};
        ReadableRegionCache pinfo_read{};
        WritableRegionCache pinfo_write{};
    };
    thread_local ResetFlagRegions tl_regions{};
    if (tl_regions.base != base) {
        tl_regions = {};
        tl_regions.base = base;
    }
    const uintptr_t ent_ptr = seh_resolve_entity(base, kRvaEntityResolve, ped);
    uint32_t entity_id = 0u;
    if (ent_ptr == 0u || !safe_read_cached(ent_ptr + 0x9Cu, entity_id, tl_regions.ent)) {
        return false;
    }
    const uintptr_t player_info = seh_call_u32_to_ptr(base, kRvaGetPlayerInfoByEntId, entity_id);
    if (player_info < 0x10000u) {
        return false;
    }
    uint8_t cur = 0u;
    if (!safe_read_cached(player_info + 0x14u, cur, tl_regions.pinfo_read)) {
        return false;
    }
    return safe_write_cached(player_info + 0x14u, static_cast<uint8_t>(cur | flag_mask), tl_regions.pinfo_write);
}

bool set_ped_move_rate_unclamped(vise::NativeHandle ped,
                                 float rate,
                                 bool active) noexcept {
    if (!ped.valid() || !std::isfinite(rate)) {
        return false;
    }
    constexpr uintptr_t kRvaGetPedMoveComp = 0x04D9F7C0u; // callee of SET_PED_MOVE_RATE_OVERRIDE @ 0x04BE35F7
    static constexpr uint8_t kExpectedPrologue[12] = {
        0x89u, 0xC8u, 0x25u, 0x00u, 0x00u, 0x3Eu, 0x00u, 0x3Du, 0x00u, 0x00u, 0x06u, 0x00u
    };
    const uintptr_t base = game_image_base();
    if (base == 0u || !is_exec_rva(kRvaEntityResolve) || !is_exec_rva(kRvaGetPedMoveComp)) {
        return false;
    }
    static std::atomic<uintptr_t> s_move_comp_verified_base{0u};
    if (s_move_comp_verified_base.load(std::memory_order_acquire) != base) {
        uint8_t actual[12]{};
        if (!safe_read_bytes(base + kRvaGetPedMoveComp, actual, sizeof(actual)) ||
            std::memcmp(actual, kExpectedPrologue, sizeof(actual)) != 0) {
            return false;
        }
        s_move_comp_verified_base.store(base, std::memory_order_release);
    }
    struct MoveRateRegions {
        uintptr_t base = 0u;
        ReadableRegionCache ent{};
        WritableRegionCache move_comp{};
    };
    thread_local MoveRateRegions tl_regions{};
    if (tl_regions.base != base) {
        tl_regions = {};
        tl_regions.base = base;
    }
    const uintptr_t ent_ptr = seh_resolve_entity(base, kRvaEntityResolve, ped);
    uint32_t entity_id = 0u;
    if (ent_ptr == 0u || !safe_read_cached(ent_ptr + 0x9Cu, entity_id, tl_regions.ent)) {
        return false;
    }
    const uintptr_t move_comp = seh_call_u32_to_ptr(base, kRvaGetPedMoveComp, entity_id);
    if (move_comp < 0x10000u) {
        return false;
    }
    const float clamped = active ? std::clamp(rate, 0.25f, 4.0f) : 1.0f;
    const uint8_t latch = active ? 1u : 0u;
    return safe_write_cached(move_comp + 0x1D1Cu, clamped, tl_regions.move_comp) &&
           safe_write_cached(move_comp + 0x1D20u, latch, tl_regions.move_comp);
}

// ---------------------------------------------------------------------------
// Protagonist Switch In-Progress Flag (g_bPlayerSwitchInProgress @ 0x0A9515A0)
// ---------------------------------------------------------------------------

bool read_player_switch_in_progress(uint8_t& out_in_progress) noexcept {
    out_in_progress = 0u;
    const uintptr_t base = game_image_base();
    if (base == 0u) {
        return false;
    }
    return safe_read(base + kRvaPlayerSwitchInProg, out_in_progress);
}

bool unlock_protagonist_relationship_level() noexcept {
    const uintptr_t base = game_image_base();
    if (base == 0u || !is_exec_rva(kRvaIsRelationshipLevelLocked)) {
        return false;
    }
    uint8_t code[relationship::kLockAccessorCodeBytes]{};
    if (!safe_read_bytes(base + kRvaIsRelationshipLevelLocked, code, sizeof(code))) {
        return false;
    }
    uintptr_t global_rva = 0u;
    uint32_t lock_offset = 0u;
    if (!relationship::decode_lock_accessor_bytes(
            code, kRvaIsRelationshipLevelLocked, global_rva, lock_offset)) {
        return false;
    }
    uintptr_t mgr = 0u;
    if (!safe_read(base + global_rva, mgr) || !is_canonical_user_ptr(mgr)) {
        return false;
    }
    uint8_t cur = 0xFFu;
    if (!safe_read(mgr + lock_offset, cur) || cur > 1u) {
        return false;
    }
    const uint8_t zero = 0u;
    return safe_write_bytes(mgr + lock_offset, &zero, sizeof(zero));
}

// SET_GAME_PAUSED (1.0.2.1, inner 0x03E96360) also walks the live script
// table at 0x029D5E60/0x029D5EB0. Never do that from the overlay, or suspend
// the very scripts needed to drain the menu queue. The frame timer consumes
// these two one-shot requests at 0x022265D7 before checking user pause.
static bool request_timer_pause(uintptr_t base, bool paused) noexcept {
    constexpr uintptr_t kRequests = 0x0744627Au;
    constexpr uintptr_t kUserPause = 0x0ABBE2E0u;
    // Verify both MOV byte pairs including their RIP-relative destinations.
    constexpr uint8_t writers[] = {
        0xC6,0x05,0x23,0xF8,0x21,0x05,0x01, 0xC6,0x05,0x1D,0xF8,0x21,0x05,0x00, 0xC3,0xCC,
        0xC6,0x05,0x13,0xF8,0x21,0x05,0x00, 0xC6,0x05,0x0D,0xF8,0x21,0x05,0x01, 0xC3
    };
    WritableRegionCache region{};
    if ((base & 1u) || !matches_code_prologue(base, 0x02226A50u, writers, sizeof(writers)) ||
        !is_writable_region_cached(base + kRequests, sizeof(short), region)) {
        return false;
    }
    uint8_t applied = 0;
    if (paused && (!safe_read(base + kUserPause, applied) || applied != 0)) return false;
#ifdef _WIN32
    auto* requests = reinterpret_cast<volatile short*>(base + kRequests);
#if defined(_MSC_VER)
    __try {
#endif
        // Publish both bytes together. OFF also cancels an unconsumed ON.
        if (paused) return InterlockedCompareExchange16(requests, 0x0001, 0) == 0;
        InterlockedExchange16(requests, 0x0100);
        return true;
#if defined(_MSC_VER)
    } __except (EXCEPTION_EXECUTE_HANDLER) {
        return false;
    }
#endif
#else
    return platform::guarded<bool>(
        [&]() noexcept {
            auto* requests = reinterpret_cast<int16_t*>(base + kRequests);
            // Publish both bytes together. OFF also cancels an unconsumed ON.
            if (paused) {
                int16_t expected = 0;
                return std::atomic_ref<int16_t>(*requests).compare_exchange_strong(expected, 0x0001,
                                                                                   std::memory_order_acq_rel);
            }
            std::atomic_ref<int16_t>(*requests).store(0x0100, std::memory_order_release);
            return true;
        },
        []() noexcept { return false; });
#endif
}

bool GamePause::set(bool paused) noexcept {
    if (paused == active()) return true;
    // Retain the validated image for release, even during implicit DLL detach
    // when the global image cache may already have been destroyed.
    const uintptr_t base = paused ? game_image_base() : base_;
    if (!request_timer_pause(base, paused)) {
        resume_pending_ = !paused;
        return false;
    }
    base_ = paused ? base : 0;
    resume_pending_ = false;
    return true;
}

// Clock Pause Safety Wrapper (CLOCK::PAUSE_CLOCK null-handler crash guard)
bool set_clock_paused_safe(const natives::Invoker& inv, bool paused) noexcept {
    const uintptr_t base = game_image_base();
    if (base == 0u) {
        if (!inv.ready()) {
            return false;
        }
        inv.call<void>(natives::hash::PAUSE_CLOCK, paused);
        return true;
    }

    static constexpr uint8_t kExpectedHandlerPrologue[13] = {
        0x56u, 0x48u, 0x83u, 0xECu, 0x30u, 0x48u, 0x8Du,
        0x74u, 0x24u, 0x2Cu, 0x48u, 0x89u, 0xF1u
    };
    bool probe_ready = false;
    bool has_handler = false;
    if (is_exec_rva(kRvaGetCurrentScriptHandler)) {
        uint8_t actual[sizeof(kExpectedHandlerPrologue)]{};
        if (safe_read_bytes(base + kRvaGetCurrentScriptHandler, actual, sizeof(actual)) &&
            std::memcmp(actual, kExpectedHandlerPrologue, sizeof(actual)) == 0) {
            probe_ready = true;
            has_handler = (seh_call_void_to_ptr(base, kRvaGetCurrentScriptHandler) >= 0x10000u);
        }
    }

    const ClockPauseRoute route = select_clock_pause_route(true, probe_ready, has_handler);
    if (route == ClockPauseRoute::Native && inv.ready()) {
        inv.call<void>(natives::hash::PAUSE_CLOCK, paused);
        return true;
    }

    const uint8_t flag = paused ? 1u : 0u;
    return safe_write(base + kRvaClockPaused, flag);
}

// ---------------------------------------------------------------------------
// Ped Script Lock Table Direct Unlock (VI 1.0.2.1 CPed lock table)
// ---------------------------------------------------------------------------

namespace {

using PedLockCompFn = uintptr_t(VISE_GAME_CALL*)(uintptr_t cped);
using PedLockRemoveFn = void(VISE_GAME_CALL*)(uintptr_t lock_table, int32_t lock_kind, uint64_t packed_key64);

bool verify_ped_lock_prologues(uintptr_t base) noexcept {
    static constexpr uint8_t kCompSig[16] = {
        0x41u, 0x56u, 0x56u, 0x57u, 0x55u, 0x53u, 0x48u, 0x8Bu,
        0x15u, 0xABu, 0xECu, 0x77u, 0x05u, 0x8Bu, 0x82u, 0x48u
    };
    static constexpr uint8_t kRemoveSig[16] = {
        0x41u, 0x57u, 0x41u, 0x56u, 0x41u, 0x55u, 0x41u, 0x54u,
        0x56u, 0x57u, 0x55u, 0x53u, 0x48u, 0x83u, 0xECu, 0x48u
    };
    return matches_code_prologue(base, kRvaPedLockComp, kCompSig, sizeof(kCompSig)) &&
           matches_code_prologue(base, kRvaPedLockTableRemove, kRemoveSig, sizeof(kRemoveSig));
}

void push_unique_tid(uint32_t* tids, size_t& count, size_t cap, uint32_t tid) noexcept {
    for (size_t i = 0u; i < count; ++i) {
        if (tids[i] == tid) {
            return;
        }
    }
    if (count < cap) {
        tids[count++] = tid;
    }
}

bool seh_clear_ped_script_lock(uintptr_t base,
                               uintptr_t cped_ptr,
                               int32_t lock_kind,
                               bool has_owner_tid,
                               uint32_t owner_tid,
                               uint32_t cur_tid,
                               bool drain_all_script_locks) noexcept {
#ifdef _WIN32
    __try {
#else
    return platform::guarded<bool>([&]() noexcept -> bool {
#endif
        if (!is_readable_region(cped_ptr, 0x40u)) {
            return false;
        }
        if (*reinterpret_cast<const uint8_t*>(cped_ptr + 0x30u) != 3u) {
            return false;
        }
        auto comp_fn = reinterpret_cast<PedLockCompFn>(base + kRvaPedLockComp);
        auto remove_fn = reinterpret_cast<PedLockRemoveFn>(base + kRvaPedLockTableRemove);
        const uintptr_t comp = comp_fn(cped_ptr);
        if (!is_canonical_user_ptr(comp)) {
            return false;
        }
        const uintptr_t lock_table = comp + 0x10u;

        uint32_t tids[64]{};
        size_t tid_count = 0u;
        if (has_owner_tid) {
            push_unique_tid(tids, tid_count, 64u, owner_tid);
        }
        push_unique_tid(tids, tid_count, 64u, cur_tid);
        push_unique_tid(tids, tid_count, 64u, 0u);

        if (drain_all_script_locks && lock_kind >= 0 && lock_kind <= 8) {
            const uintptr_t bucket_addr =
                lock_table + 8u + (static_cast<uintptr_t>(lock_kind) << 4u);
            if (is_readable_region(bucket_addr, 16u)) {
                const uint32_t group_count = *reinterpret_cast<const uint32_t*>(bucket_addr);
                const uint32_t active_count = *reinterpret_cast<const uint32_t*>(bucket_addr + 4u);
                const uintptr_t groups_ptr = *reinterpret_cast<const uintptr_t*>(bucket_addr + 8u);
                if (group_count > 0u && group_count <= 64u && active_count > 0u &&
                    is_readable_region(groups_ptr, static_cast<size_t>(group_count) * 0x90u)) {
                    for (uint32_t g = 0u; g < group_count && tid_count < 64u; ++g) {
                        const uintptr_t group_addr =
                            groups_ptr + static_cast<uintptr_t>(g) * 0x90u;
                        const auto* ctrl = reinterpret_cast<const uint8_t*>(group_addr);
                        for (uint32_t s = 0u; s < 16u && tid_count < 64u; ++s) {
                            if ((ctrl[s] & 0x80u) != 0u) {
                                continue;
                            }
                            const uintptr_t slot_addr =
                                group_addr + 0x10u + static_cast<uintptr_t>(s) * 8u;
                            const uint32_t slot_tid = *reinterpret_cast<const uint32_t*>(slot_addr);
                            const uint32_t slot_src =
                                *reinterpret_cast<const uint32_t*>(slot_addr + 4u);
                            if (slot_src == kPedScriptLockSourceHash) {
                                push_unique_tid(tids, tid_count, 64u, slot_tid);
                            }
                        }
                    }
                }
            }
        }

        for (size_t i = 0u; i < tid_count; ++i) {
            remove_fn(lock_table, lock_kind, pack_ped_lock_key(tids[i], kPedScriptLockSourceHash));
        }
        return true;
#ifdef _WIN32
    } __except (EXCEPTION_EXECUTE_HANDLER) {
        return false;
    }
#else
    }, []() noexcept { return false; });
#endif
}

} // namespace

bool clear_ped_script_lock(vise::NativeHandle ped,
                           PedLockKind kind,
                           bool has_owner_tid,
                           int32_t owner_tid,
                           int32_t cur_tid,
                           bool drain_all_script_locks) noexcept {
    if (!ped.valid()) {
        return false;
    }
    const uintptr_t base = game_image_base();
    if (base == 0u || !verify_ped_lock_prologues(base)) {
        return false;
    }
    const uintptr_t ent_ptr = seh_resolve_entity(base, kRvaEntityResolve, ped);
    if (!is_canonical_user_ptr(ent_ptr)) {
        return false;
    }
    return seh_clear_ped_script_lock(base,
                                     ent_ptr,
                                     static_cast<int32_t>(kind),
                                     has_owner_tid,
                                     static_cast<uint32_t>(owner_tid),
                                     static_cast<uint32_t>(cur_tid),
                                     drain_all_script_locks);
}

// ---------------------------------------------------------------------------
// Vehicle Mod / Nitrous Part Query
// ---------------------------------------------------------------------------

bool read_vehicle_mod_part(vise::NativeHandle vehicle,
                           uint32_t category_hash,
                           uint32_t& out_part_hash) noexcept {
    out_part_hash = 0u;
    const uintptr_t base = game_image_base();
    if (base == 0u || !vehicle.valid() ||
        !is_exec_rva(kRvaEntityResolve) ||
        !is_exec_rva(kRvaVehicleModComp) ||
        !is_exec_rva(kRvaVehicleModPartGet)) {
        return false;
    }
    const uintptr_t ent_ptr = seh_resolve_entity(base, kRvaEntityResolve, vehicle);
    uint32_t entity_id = 0u;
    if (ent_ptr == 0u || !safe_read(ent_ptr + 0x9Cu, entity_id)) {
        return false;
    }
    if (seh_call_u32_to_ptr(base, kRvaVehicleModComp, entity_id) == 0u) {
        return false;
    }
    return seh_read_vehicle_mod_part(base, entity_id, category_hash, &out_part_hash);
}

// ---------------------------------------------------------------------------
// Verified 1.0.2.1 Vehicle Paints, Window Tints & Cosmetic Trait Enumerators
// ---------------------------------------------------------------------------

bool find_closest_paint_mod_item(const std::vector<PaintModItem>& items,
                                 uint8_t target_r,
                                 uint8_t target_g,
                                 uint8_t target_b,
                                 uint32_t preferred_slot_hash,
                                 uint32_t& out_mod_item_hash) noexcept {
    out_mod_item_hash = 0u;
    if (items.empty()) {
        return false;
    }

    auto search_pass = [&](bool require_slot) -> bool {
        uint64_t best_dist_sq = std::numeric_limits<uint64_t>::max();
        uint32_t best_hash = 0u;
        bool found = false;
        for (const auto& item : items) {
            if (item.mod_item_hash == 0u) {
                continue;
            }
            if (require_slot && preferred_slot_hash != 0u && item.slot_hash != preferred_slot_hash) {
                continue;
            }
            const int64_t dr = static_cast<int64_t>(item.r) - static_cast<int64_t>(target_r);
            const int64_t dg = static_cast<int64_t>(item.g) - static_cast<int64_t>(target_g);
            const int64_t db = static_cast<int64_t>(item.b) - static_cast<int64_t>(target_b);
            const uint64_t dist_sq = static_cast<uint64_t>(dr * dr + dg * dg + db * db);
            if (!found || dist_sq < best_dist_sq) {
                best_dist_sq = dist_sq;
                best_hash = item.mod_item_hash;
                found = true;
            }
        }
        if (found) {
            out_mod_item_hash = best_hash;
        }
        return found;
    };

    if (preferred_slot_hash != 0u && search_pass(true)) {
        return true;
    }
    return search_pass(false);
}

namespace {

struct ModItemIndex {
    uintptr_t offsets = 0;
    uintptr_t heap = 0;
    uint32_t count = 0;
};

ModItemIndex read_item_catalog_index(uintptr_t catalog_rva) noexcept {
    ModItemIndex index{};
    const uintptr_t base = game_image_base();
    uintptr_t catalog = 0;
    uint32_t capacity = 0;
    constexpr uint32_t kMaxCatalogEntries = 1u << 20;
    if (base == 0u ||
        !safe_read(base + catalog_rva, catalog) || catalog < 0x10000u ||
        !safe_read(base + kRvaItemDatabaseBase, index.heap) || index.heap < 0x10000u ||
        !safe_read(catalog + 0x10u, capacity) ||
        !safe_read(catalog + 0x14u, index.count) ||
        !safe_read(catalog + 0x18u, index.offsets) ||
        index.count > capacity || index.count > kMaxCatalogEntries ||
        index.offsets < 0x10000u) {
        return {};
    }
    return index;
}

ModItemIndex read_mod_item_index() noexcept {
    return read_item_catalog_index(kRvaModItemCatalog);
}

uintptr_t read_mod_item(const ModItemIndex& index,
                        uint32_t i,
                        ReadableRegionCache& offset_cache,
                        ReadableRegionCache& heap_cache) noexcept {
    uint32_t offset = 0;
    if (!safe_read_bytes_cached(index.offsets + static_cast<uintptr_t>(i) * sizeof(offset),
                                &offset, sizeof(offset), offset_cache) ||
        offset == 0 || index.heap > std::numeric_limits<uintptr_t>::max() - offset - 0x70u) {
        return 0;
    }
    const uintptr_t item = index.heap + offset;
    uint8_t valid = 0;
    return safe_read_cached(item + 0x19u, valid, heap_cache) && valid == 1u ? item : 0;
}

bool is_body_paint_slot(uint32_t slot) noexcept {
    return slot == kSlotPaint1 || slot == kSlotPaint2 || slot == kSlotPaint3 || slot == kSlotPaintSecondary;
}

void append_paint(const natives::Invoker& inv, std::vector<PaintModItem>& out, uint32_t slot, uint32_t hash) {
    int32_t r = 0;
    int32_t g = 0;
    int32_t b = 0;
    if (hash != 0 && inv.call<bool>(natives::hash::GET_PURCHASABLE_PAINT_RGB, hash, &r, &g, &b)) {
        out.push_back({hash, slot,
            static_cast<uint8_t>(std::clamp(r, 0, 255)),
            static_cast<uint8_t>(std::clamp(g, 0, 255)),
            static_cast<uint8_t>(std::clamp(b, 0, 255))});
    }
}

// Copies a managed hash array out of the game and decodes stride 4 or stride 8.
bool read_managed_slot_hashes(uintptr_t array, std::vector<uint32_t>& hashes) {
    hashes.clear();
    if (array < 0x10000u) {
        return false;
    }
    uint32_t header[3]{};
    if (!safe_read_bytes(array + 0x08u, header, sizeof(header))) {
        return false;
    }
    const ManagedHashStride kind = classify_managed_hash_stride(header[0], header[1], header[2]);
    if (kind == ManagedHashStride::Reject) {
        return false;
    }
    const std::size_t elem = kind == ManagedHashStride::WideU64 ? sizeof(uint64_t) : sizeof(uint32_t);
    const std::size_t payload_bytes = static_cast<std::size_t>(header[0]) * elem;
    std::vector<uint8_t> image(0x28u + payload_bytes);
    std::memcpy(image.data() + 0x08u, header, sizeof(header));
    if (!safe_read_bytes(array + 0x28u, image.data() + 0x28u, payload_bytes)) {
        return false;
    }
    return collect_managed_slot_hashes(image.data(), image.size(), hashes);
}

} // namespace

namespace {

bool item_has_trait_cached(uintptr_t item,
                           uint32_t trait_id,
                           ReadableRegionCache& item_cache,
                           ReadableRegionCache& trait_cache) noexcept {
    uint32_t total = 0u;
    uint8_t start = 0u;
    uint8_t id_offset = 0u;
    uintptr_t base = 0u;
    if (!safe_read_cached(item + 0x2Cu, total, item_cache) ||
        !safe_read_cached(item + 0x70u, start, item_cache) ||
        !safe_read_cached(item + 0x71u, id_offset, item_cache) ||
        !safe_read_cached(item + 0x50u, base, item_cache) ||
        base < 0x10000u || total <= start || total - start > 64u) return false;

    const uintptr_t traits = base + static_cast<uintptr_t>(id_offset) * sizeof(uint32_t);
    for (uint32_t t = 0; t < total - start; ++t) {
        uint32_t tid = 0u;
        if (!safe_read_cached(traits + t * sizeof(uint32_t), tid, trait_cache)) return false;
        if (tid == trait_id) return true;
    }
    return false;
}


} // namespace

bool read_vehicle_mods(vise::NativeHandle vehicle, std::vector<uint32_t>& installed, uint32_t& plate_style,
                       VehicleFactoryState* factory_state) {
    if (factory_state) *factory_state = {};
    const auto base = game_image_base();
    if (!vehicle.valid() || base == 0 || !is_exec_rva(kRvaVehicleResolve) || !is_exec_rva(kRvaVehicleModComp)) return false;

    const auto entity = seh_resolve_entity(base, kRvaVehicleResolve, vehicle);
    uint32_t id = 0;
    if (entity == 0 || !safe_read(entity + 0x9Cu, id) || id == 0) return false;

    // CVehicleModComponent's installed item array, documented in player-swap-and-mods-1.0.2.1.md.
    const auto component = seh_call_u32_to_ptr(base, kRvaVehicleModComp, id);
    uint32_t count = 0;
    uintptr_t items = 0;
    if (component != 0 && (!safe_read(component + 0x304u, count) || count > 256u ||
        !safe_read(component + 0x308u, items))) return false;

    const auto read_state = [component]() {
        return read_factory_state(component, [](uintptr_t address, VehicleFactoryState& result) {
            return safe_read(address, result);
        });
    };
    const auto before = factory_state ? read_state() : VehicleFactoryState{};
    ReadableRegionCache list_cache{}, item_cache{}, trait_cache{};
    std::vector<uint32_t> mods;
    mods.reserve(count);
    uint32_t style = 0;
    for (uint32_t i = 0; i < count; ++i) {
        uintptr_t item = 0;
        uint32_t hash = 0;
        if (!safe_read_cached(items + i * sizeof(uintptr_t), item, list_cache) || item == 0 ||
            !safe_read_cached(item + 0x20u, hash, item_cache) || hash == 0) return false;
        if (std::ranges::find(mods, hash) == mods.end()) mods.push_back(hash);
        if (item_has_trait_cached(item, kTraitPlateStyle, item_cache, trait_cache)) style = hash;
    }
    if (factory_state && component) {
        uint32_t after_count = 0;
        uintptr_t after_items = 0;
        if (before != read_state() || !safe_read(component + 0x304u, after_count) ||
            !safe_read(component + 0x308u, after_items) || after_count != count || after_items != items)
            return false;
        *factory_state = before;
    }
    installed = std::move(mods);
    plate_style = style;
    return true;
}

std::vector<uint32_t> read_vehicle_light_groups() {
    const auto base = game_image_base();
    uint32_t count = 0;
    uintptr_t hashes = 0;
    // Reverse array of registered C1C light-group hashes (vehicle-paints-cosmetics-1.0.2.1.md).
    if (base == 0 || !safe_read(base + 0x0763B514u, count) || count == 0 || count > 64u ||
        !safe_read(base + 0x0763B528u, hashes)) return {};
    std::vector<uint32_t> groups(count);
    if (!safe_read_bytes(hashes, groups.data(), groups.size() * sizeof(uint32_t))) return {};
    std::erase(groups, 0u);
    std::ranges::sort(groups);
    groups.erase(std::unique(groups.begin(), groups.end()), groups.end());
    return groups;
}

std::vector<uint32_t> enumerate_trait_mod_items(uint32_t trait_id) noexcept {
    std::vector<uint32_t> out;
    const auto index = read_mod_item_index();
    ReadableRegionCache offset_cache{};
    ReadableRegionCache heap_cache{};
    ReadableRegionCache trait_cache{};
    try {
        for (uint32_t i = 0; i < index.count; ++i) {
            const uintptr_t item_ptr = read_mod_item(index, i, offset_cache, heap_cache);
            if (item_ptr == 0 || !item_has_trait_cached(item_ptr, trait_id, heap_cache, trait_cache)) {
                continue;
            }
            uint32_t mod_hash = 0u;
            if (safe_read_cached(item_ptr + 0x20u, mod_hash, heap_cache) && mod_hash != 0u) {
                out.push_back(mod_hash);
            }
        }
    } catch (...) {
        out.clear();
    }
    return out;
}

std::vector<LiveVehiclePreset> enumerate_live_vehicle_presets(const natives::Invoker& inv,
                                                              size_t max_entries) noexcept {
    std::vector<LiveVehiclePreset> raw;
    const auto index = read_item_catalog_index(kRvaVehiclePresetCatalog);
    if (index.count == 0u || max_entries == 0u) {
        return raw;
    }
    ReadableRegionCache offset_cache{};
    ReadableRegionCache heap_cache{};
    try {
        const size_t limit = std::min<size_t>(index.count, max_entries);
        raw.reserve(limit);
        for (uint32_t i = 0u; i < index.count && raw.size() < limit; ++i) {
            const uintptr_t entry = read_mod_item(index, i, offset_cache, heap_cache);
            if (entry == 0u) {
                continue;
            }
            uint32_t preset_hash = 0u;
            if (!safe_read_cached(entry + 0x20u, preset_hash, heap_cache) || preset_hash == 0u) {
                continue;
            }
            uint32_t make_item = 0u;
            if (inv.ready()) {
                make_item = inv.call<uint32_t>(natives::hash::GET_VEHICLE_PRESET_MAKE_ITEM, preset_hash);
            }
            raw.push_back(LiveVehiclePreset{preset_hash, make_item});
        }
        return normalize_live_vehicle_presets(std::move(raw));
    } catch (...) {
        return {};
    }
}

std::vector<LiveVehiclePreset> enumerate_vehicle_presets(const natives::Invoker& inv,
                                                         vise::NativeHandle vehicle) noexcept {
    if (!inv.ready() || !vehicle.valid()) {
        return {};
    }
    try {
        alignas(16) uint64_t buf[8]{};
        inv.call<void>(natives::hash::GET_POSSIBLE_PRESETS_FOR_VEHICLE, vehicle, buf);
        const uintptr_t array = static_cast<uintptr_t>(buf[0]);
        std::vector<uint32_t> hashes;
        if (!read_managed_slot_hashes(array, hashes)) {
            return {};
        }

        std::vector<LiveVehiclePreset> raw;
        raw.reserve(hashes.size());
        for (const uint32_t preset_hash : hashes) {
            if (preset_hash == 0u) {
                continue;
            }
            const uint32_t make_item =
                inv.call<uint32_t>(natives::hash::GET_VEHICLE_PRESET_MAKE_ITEM, preset_hash);
            raw.push_back(LiveVehiclePreset{preset_hash, make_item});
        }
        return normalize_live_vehicle_presets(std::move(raw));
    } catch (...) {
        return {};
    }
}

std::vector<PaintModItem> enumerate_paint_mod_items(const natives::Invoker& inv) noexcept {
    std::vector<PaintModItem> out;
    if (!inv.ready()) {
        return out;
    }
    const auto index = read_mod_item_index();
    ReadableRegionCache offset_cache{};
    ReadableRegionCache heap_cache{};
    ReadableRegionCache meta_cache{};
    try {
        for (uint32_t i = 0; i < index.count; ++i) {
            const uintptr_t item = read_mod_item(index, i, offset_cache, heap_cache);
            uintptr_t metadata = 0;
            uint32_t slot = 0;
            uint32_t hash = 0;
            // Select by the actual slot and let the native validate the paint trait and definition.
            if (item != 0 && safe_read_cached(item + 0x10u, metadata, heap_cache) && metadata >= 0x10000u &&
                safe_read_cached(metadata + 0x0Cu, slot, meta_cache) && is_body_paint_slot(slot) &&
                safe_read_cached(item + 0x20u, hash, heap_cache)) {
                append_paint(inv, out, slot, hash);
            }
        }
    } catch (...) {
        out.clear();
    }
    return out;
}

std::vector<PaintModItem> enumerate_vehicle_paint_items(const natives::Invoker& inv,
                                                       vise::NativeHandle vehicle) noexcept {
    std::vector<PaintModItem> out;
    try {
        for (const uint32_t slot : {kSlotPaint1, kSlotPaint2}) {
            alignas(16) uint64_t buf[8]{};
            inv.call<void>(natives::hash::GET_MOD_ITEMS_IN_VEHICLE_SLOT, vehicle, slot, buf);
            const uintptr_t array = static_cast<uintptr_t>(buf[0]);
            // Count, capacity, and stride live at +0x08. Elements start at +0x28.
            // Stride 8 is a wide u64 slot (emergency and service kits). Do not skip it.
            std::vector<uint32_t> hashes;
            if (!read_managed_slot_hashes(array, hashes)) {
                continue;
            }
            for (const uint32_t hash : hashes) {
                append_paint(inv, out, slot, hash);
            }
        }
    } catch (...) {
        out.clear();
    }
    return out;
}

// ---------------------------------------------------------------------------
// Custom License Plate Text Pipeline (CPlateData, max 8 chars)
// ---------------------------------------------------------------------------

std::string sanitize_plate_text(std::string_view raw) {
    std::string filtered;
    filtered.reserve(std::min(raw.size(), kMaxPlateTextLen));

    for (unsigned char ch : raw) {
        if (ch >= 'a' && ch <= 'z') {
            ch = static_cast<unsigned char>(ch - ('a' - 'A'));
        }
        const bool is_alpha = (ch >= 'A' && ch <= 'Z');
        const bool is_digit = (ch >= '0' && ch <= '9');
        const bool is_space = (ch == ' ');
        if (!is_alpha && !is_digit && !is_space) {
            continue;
        }
        if (is_space && filtered.empty()) {
            continue;
        }
        filtered.push_back(static_cast<char>(ch));
        if (filtered.size() >= kMaxPlateTextLen) {
            break;
        }
    }

    while (!filtered.empty() && filtered.back() == ' ') {
        filtered.pop_back();
    }
    return filtered;
}

bool plate_writer_ready() noexcept {
    const uintptr_t base = game_image_base();
    return base != 0u &&
           is_exec_rva(kRvaVehicleResolve) &&
           is_exec_rva(kRvaVehicleVisualC16) &&
           is_exec_rva(kRvaGetPlateData) &&
           is_exec_rva(kRvaSetPlateText) &&
           is_exec_rva(kRvaApplyPlateShader) &&
           is_exec_rva(kRvaVehicleModCompC1E) &&
           is_exec_rva(kRvaGetPlateText);
}

bool read_vehicle_plate_text(vise::NativeHandle vehicle, std::string& out_text) noexcept {
    out_text.clear();
    const uintptr_t base = game_image_base();
    if (base == 0u || !vehicle.valid() || !plate_read_exec_ready(base)) {
        return false;
    }
    char raw_buf[9]{};
    if (!seh_read_vehicle_plate_text(base, vehicle, raw_buf)) {
        return false;
    }
    try {
        out_text = sanitize_plate_text(raw_buf);
    } catch (...) {
        out_text.clear();
        return false;
    }
    return !out_text.empty();
}

bool set_vehicle_plate_text(vise::NativeHandle vehicle,
                            std::string_view raw_text,
                            std::string* out_applied) noexcept {
    if (out_applied != nullptr) {
        out_applied->clear();
    }
    std::string sanitized;
    try {
        sanitized = sanitize_plate_text(raw_text);
    } catch (...) {
        return false;
    }
    if (sanitized.empty() || !vehicle.valid() || !plate_writer_ready()) {
        return false;
    }
    const uintptr_t base = game_image_base();
    if (base == 0u) {
        return false;
    }
    char decoded_buf[9]{};
    if (!seh_set_vehicle_plate_text(base, vehicle, sanitized.c_str(), decoded_buf)) {
        return false;
    }
    if (out_applied != nullptr) {
        try {
            std::string trimmed = sanitize_plate_text(decoded_buf);
            *out_applied = trimmed.empty() ? sanitized : std::move(trimmed);
        } catch (...) {
            out_applied->clear();
        }
    }
    return true;
}

// ---------------------------------------------------------------------------
// Loaded Weather Table
// ---------------------------------------------------------------------------

std::vector<uint32_t> read_loaded_weather_hashes() noexcept {
    std::vector<uint32_t> out;
    const uintptr_t base = game_image_base();
    if (base == 0u) {
        return out;
    }
    ReadableRegionCache image_cache{};
    uint32_t count = 0u;
    uintptr_t table = 0u;
    if (!safe_read_cached(base + kRvaWeatherCount, count, image_cache) || count == 0u || count > 512u ||
        !safe_read_cached(base + kRvaWeatherTable, table, image_cache) || table == 0u) {
        return out;
    }
    out.reserve(count);
    ReadableRegionCache table_cache{};
    for (uint32_t i = 0u; i < count; ++i) {
        uint32_t h = 0u;
        if (!safe_read_cached(table + static_cast<uintptr_t>(i) * 0x38u, h, table_cache)) {
            break;
        }
        if (h != 0u && std::find(out.begin(), out.end(), h) == out.end()) {
            out.push_back(h);
        }
    }
    return out;
}

bool read_weather_frozen_flag(uint8_t& out_frozen) noexcept {
    out_frozen = 0u;
    const uintptr_t base = game_image_base();
    return base != 0u && safe_read(base + kRvaWeatherFrozen, out_frozen);
}

// ---------------------------------------------------------------------------
// Ped ModelInfo Lookup (binary-verified 1.0.2.1 CModelInfo 0x076D5C98..0x076D5CC0)
// ---------------------------------------------------------------------------

uint64_t pick_loaded_ped_model_hash64(size_t pick_index) noexcept {
    const uintptr_t base = game_image_base();
    if (base == 0u) {
        return 0u;
    }
    ReadableRegionCache image_cache{};
    uintptr_t slot_base = 0u;
    uint32_t stride = 0u;
    uint32_t max_slots = 0u;
    uintptr_t bitmap = 0u;
    if (!safe_read_cached(base + 0x076D5C98u, slot_base, image_cache) ||
        !safe_read_cached(base + 0x076D5CA0u, stride, image_cache) ||
        !safe_read_cached(base + 0x076D5CA8u, max_slots, image_cache) ||
        !safe_read_cached(base + 0x076D5CC0u, bitmap, image_cache)) {
        return 0u;
    }
    if (slot_base == 0u || stride == 0u || bitmap == 0u || max_slots == 0u || max_slots > 0x3FFFFFu) {
        return 0u;
    }

    ReadableRegionCache bitmap_cache{};
    ReadableRegionCache slot_cache{};
    ReadableRegionCache info_cache{};
    uint64_t first = 0u;
    size_t seen = 0u;
    for (uint32_t s = 0u; s < max_slots; ++s) {
        uint8_t byte_val = 0u;
        if (!safe_read_cached(bitmap + static_cast<uintptr_t>(s >> 3u), byte_val, bitmap_cache)) {
            break;
        }
        if (((byte_val >> (s & 7u)) & 1u) == 0u) {
            continue;
        }
        uintptr_t info = 0u;
        if (!safe_read_cached(slot_base + static_cast<uintptr_t>(s) * stride, info, slot_cache) || info == 0u) {
            continue;
        }
        uint8_t type_byte = 0u;
        if (!safe_read_cached(info + 0x99u, type_byte, info_cache) || (type_byte & 0x07u) != 6u) {
            continue;
        }
        uint64_t h = 0u;
        if (!safe_read_cached(info + 0x60u, h, info_cache) || h == 0u) {
            continue;
        }
        if (first == 0u) {
            first = h;
        }
        if (seen++ == pick_index) {
            return h;
        }
    }
    return first;
}

std::vector<LiveModelEntry> enumerate_loaded_ped_models(size_t max_entries) noexcept {
    std::vector<LiveModelEntry> out;
    if (max_entries == 0u) {
        return out;
    }
    const uintptr_t base = game_image_base();
    if (base == 0u) {
        return out;
    }
    ReadableRegionCache image_cache{};
    uintptr_t slot_base = 0u;
    uint32_t stride = 0u;
    uint32_t max_slots = 0u;
    uintptr_t bitmap = 0u;
    if (!safe_read_cached(base + kRvaModelSlotArray, slot_base, image_cache) ||
        !safe_read_cached(base + kRvaModelSlotStride, stride, image_cache) ||
        !safe_read_cached(base + kRvaModelMaxSlots, max_slots, image_cache) ||
        !safe_read_cached(base + kRvaModelOccupiedBitmap, bitmap, image_cache)) {
        return out;
    }
    if (slot_base < 0x10000u || stride == 0u || stride > 0x1000u ||
        bitmap < 0x10000u || max_slots == 0u || max_slots > 0x3FFFFFu) {
        return out;
    }

    try {
        ReadableRegionCache bitmap_cache{};
        ReadableRegionCache slot_cache{};
        ReadableRegionCache info_cache{};
        std::unordered_set<uint64_t> seen;
        seen.reserve(std::min<size_t>(max_entries, 1024u));
        for (uint32_t s = 0u; s < max_slots && out.size() < max_entries; ++s) {
            uint8_t byte_val = 0u;
            if (!safe_read_cached(bitmap + static_cast<uintptr_t>(s >> 3u), byte_val, bitmap_cache)) {
                break;
            }
            if (((byte_val >> (s & 7u)) & 1u) == 0u) {
                continue;
            }
            uintptr_t info = 0u;
            if (!safe_read_cached(slot_base + static_cast<uintptr_t>(s) * stride, info, slot_cache) ||
                info < 0x10000u) {
                continue;
            }
            uint8_t type_byte = 0u;
            if (!safe_read_cached(info + 0x99u, type_byte, info_cache) || (type_byte & 0x07u) != 6u) {
                continue;
            }
            uint64_t h = 0u;
            if (!safe_read_cached(info + 0x60u, h, info_cache) || h == 0u) {
                continue;
            }
            if (!seen.insert(h).second) {
                continue;
            }
            const char* known = lookup_best_ped_name(h);
            LiveModelEntry entry{};
            entry.hash64 = h;
            entry.is_known = (known[0] != '\0');
            entry.label = entry.is_known ? std::string(known) : ("Ped " + format_hash64(h));
            out.push_back(std::move(entry));
        }
        std::sort(out.begin(), out.end(), [](const LiveModelEntry& a, const LiveModelEntry& b) {
            if (a.is_known != b.is_known) {
                return a.is_known > b.is_known;
            }
            return a.label < b.label;
        });
    } catch (...) {
        out.clear();
    }
    return out;
}

std::vector<LiveModelEntry> enumerate_loaded_object_models(size_t max_entries) noexcept {
    std::vector<LiveModelEntry> out;
    if (max_entries == 0u) {
        return out;
    }
    const uintptr_t base = game_image_base();
    if (base == 0u) {
        return out;
    }
    ReadableRegionCache image_cache{};
    uintptr_t slot_base = 0u;
    uint32_t stride = 0u;
    uint32_t max_slots = 0u;
    uintptr_t bitmap = 0u;
    if (!safe_read_cached(base + kRvaModelSlotArray, slot_base, image_cache) ||
        !safe_read_cached(base + kRvaModelSlotStride, stride, image_cache) ||
        !safe_read_cached(base + kRvaModelMaxSlots, max_slots, image_cache) ||
        !safe_read_cached(base + kRvaModelOccupiedBitmap, bitmap, image_cache)) {
        return out;
    }
    if (slot_base < 0x10000u || stride == 0u || stride > 0x1000u ||
        bitmap < 0x10000u || max_slots == 0u || max_slots > 0x3FFFFFu) {
        return out;
    }

    try {
        ReadableRegionCache bitmap_cache{};
        ReadableRegionCache slot_cache{};
        ReadableRegionCache info_cache{};
        std::unordered_set<uint64_t> seen;
        seen.reserve(std::min<size_t>(max_entries, 1024u));
        for (uint32_t s = 0u; s < max_slots && out.size() < max_entries; ++s) {
            uint8_t byte_val = 0u;
            if (!safe_read_cached(bitmap + static_cast<uintptr_t>(s >> 3u), byte_val, bitmap_cache)) {
                break;
            }
            if (((byte_val >> (s & 7u)) & 1u) == 0u) {
                continue;
            }
            uintptr_t info = 0u;
            if (!safe_read_cached(slot_base + static_cast<uintptr_t>(s) * stride, info, slot_cache) ||
                info < 0x10000u) {
                continue;
            }
            // Binary-verified 1.0.2.1 _IS_THIS_MODEL_AN_OBJECT (0x04482590):
            // checks (info+0x52 & 2) != 0, excluding vehicles (type==5) and peds (type==6).
            uint8_t flags52 = 0u;
            uint8_t type_byte = 0u;
            if (!safe_read_cached(info + 0x52u, flags52, info_cache) || (flags52 & 0x02u) == 0u ||
                !safe_read_cached(info + 0x99u, type_byte, info_cache)) {
                continue;
            }
            const uint8_t mi_type = static_cast<uint8_t>(type_byte & 0x07u);
            if (mi_type == 5u || mi_type == 6u) {
                continue;
            }
            uint64_t h = 0u;
            if (!safe_read_cached(info + 0x60u, h, info_cache) || h == 0u) {
                continue;
            }
            if (!seen.insert(h).second) {
                continue;
            }
            const char* known = lookup_known_prop_name(h);
            LiveModelEntry entry{};
            entry.hash64 = h;
            entry.is_known = (known[0] != '\0');
            entry.label = entry.is_known ? std::string(known) : ("Prop " + format_hash64(h));
            out.push_back(std::move(entry));
        }
        std::sort(out.begin(), out.end(), [](const LiveModelEntry& a, const LiveModelEntry& b) {
            if (a.is_known != b.is_known) {
                return a.is_known > b.is_known;
            }
            return a.label < b.label;
        });
    } catch (...) {
        out.clear();
    }
    return out;
}

bool snapshot_ped_pool(PedPoolSnapshot& out) noexcept {
    out = {};
    const uintptr_t base = game_image_base();
    RawVehiclePool raw{};
    if (base == 0u || !read_raw_ped_pool(base, raw)) {
        return false;
    }
    try {
        out.storage = raw.storage;
        out.stride = raw.stride;
        out.capacity = raw.capacity;
        out.slots = raw.slots;
        out.mask = raw.mask;
        out.states.resize(raw.capacity);
        return safe_read_bytes(raw.slots, out.states.data(),
                               out.states.size() * sizeof(uint32_t));
    } catch (...) {
        out = {};
        return false;
    }
}

int find_spawned_ped(const natives::Invoker& inv,
                     const PedPoolSnapshot& before,
                     uint64_t model_hash,
                     vise::Vec3 target_pos,
                     vise::NativeHandle& out_ped) noexcept {
    out_ped = {};
    const uintptr_t base = game_image_base();
    RawVehiclePool raw{};
    if (base == 0u || !is_exec_rva(kRvaEntityToGuid) || !read_raw_ped_pool(base, raw)) {
        return -1;
    }
    if (raw.storage != before.storage || raw.slots != before.slots ||
        raw.capacity != before.capacity || before.states.size() != raw.capacity) {
        return -1;
    }

    std::vector<uint32_t> after;
    try {
        after.resize(raw.capacity);
    } catch (...) {
        return -1;
    }
    if (!safe_read_bytes(raw.slots, after.data(), after.size() * sizeof(uint32_t))) {
        return -1;
    }

    int matches = 0;
    float best_dist = 30.0f;
    for (size_t i = 0u; i < after.size(); ++i) {
        if (after[i] == before.states[i]) {
            continue;
        }
        if ((after[i] & raw.mask) != raw.mask) {
            continue;
        }
        const uintptr_t ped_addr = raw.storage + i * raw.stride;
        uintptr_t archetype = 0u;
        uint64_t ent_model = 0u;
        if (!safe_read(ped_addr + 0x20u, archetype) || archetype < 0x10000u ||
            !safe_read(archetype + 0x60u, ent_model) || ent_model == 0u) {
            continue;
        }
        if (model_hash != 0u && ent_model != model_hash) {
            continue;
        }
        const auto guid = seh_entity_to_guid(base, ped_addr);
        if (!pool_entity_guid_ready_for_exists(base, ped_addr, guid, raw.slots, i, after[i]) ||
            !inv.call<bool>(natives::hash::DOES_ENTITY_EXIST, guid)) {
            continue;
        }
        const auto pos = inv.call<vise::Vec3>(natives::hash::GET_ENTITY_COORDS, guid, true);
        if (!finite_vec3(pos)) {
            continue;
        }
        const float dist = std::hypot(pos.x - target_pos.x,
                                      pos.y - target_pos.y,
                                      pos.z - target_pos.z);
        if (dist > 30.0f) {
            continue;
        }
        if (matches == 0 || dist < best_dist) {
            best_dist = dist;
            out_ped = guid;
        }
        ++matches;
    }
    return (matches > 0) ? 1 : 0;
}

std::vector<NearbyPedEntry> find_nearby_peds(const natives::Invoker& inv,
                                             vise::NativeHandle player_ped,
                                             vise::Vec3 player_pos,
                                             float max_distance,
                                             size_t max_results) noexcept {
    std::vector<NearbyPedEntry> out;
    if (!inv.ready() || max_results == 0u || !finite_vec3(player_pos)) {
        return out;
    }
    const uintptr_t base = game_image_base();
    RawVehiclePool raw{};
    if (base == 0u || !is_exec_rva(kRvaEntityToGuid) || !read_raw_ped_pool(base, raw)) {
        return out;
    }

    try {
        std::vector<uint32_t> states(raw.capacity);
        if (!safe_read_bytes(raw.slots, states.data(), states.size() * sizeof(uint32_t))) {
            return out;
        }
        const float safe_max = (std::isfinite(max_distance) && max_distance > 1.0f) ? max_distance : 120.0f;

        ReadableRegionCache storage_cache{};
        ReadableRegionCache vtable_cache{};
        ReadableRegionCache slots_cache{};
        ReadableRegionCache arch_cache{};
        for (size_t i = 0u; i < states.size(); ++i) {
            if ((states[i] & raw.mask) != raw.mask) {
                continue;
            }
            const uintptr_t ped_addr = raw.storage + i * raw.stride;
            const auto guid = seh_entity_to_guid(base, ped_addr);
            if (!pool_entity_guid_ready_for_exists_cached(
                    base, ped_addr, guid, raw.slots, i, states[i],
                    storage_cache, vtable_cache, slots_cache)) {
                continue;
            }
            if (guid.lo == player_ped.lo && guid.hi == player_ped.hi) {
                continue;
            }
            if (!inv.call<bool>(natives::hash::DOES_ENTITY_EXIST, guid)) {
                continue;
            }
            const auto pos = inv.call<vise::Vec3>(natives::hash::GET_ENTITY_COORDS, guid, true);
            if (!finite_vec3(pos)) {
                continue;
            }
            const float dist = std::hypot(pos.x - player_pos.x,
                                          pos.y - player_pos.y,
                                          pos.z - player_pos.z);
            if (!std::isfinite(dist) || dist > safe_max) {
                continue;
            }

            uint64_t model64 = 0u;
            uintptr_t archetype = 0u;
            if (safe_read_cached(ped_addr + 0x20u, archetype, storage_cache) && archetype >= 0x10000u) {
                (void)safe_read_cached(archetype + 0x60u, model64, arch_cache);
            }
            if (model64 == 0u) {
                model64 = inv.call<uint64_t>(natives::hash::GET_ENTITY_MODEL, guid);
            }
            if (model64 == 0u) {
                continue;
            }

            const char* known = lookup_best_ped_name(model64);
            NearbyPedEntry entry{};
            entry.handle = guid;
            entry.model_hash64 = model64;
            entry.distance_m = dist;
            entry.label = (known[0] != '\0') ? std::string(known) : ("NPC " + format_hash64(model64));
            out.push_back(std::move(entry));
        }

        std::sort(out.begin(), out.end(), [](const NearbyPedEntry& a, const NearbyPedEntry& b) {
            return a.distance_m < b.distance_m;
        });
        if (out.size() > max_results) {
            out.resize(max_results);
        }
    } catch (...) {
        out.clear();
    }
    return out;
}

bool read_ped_body_type(vise::NativeHandle ped, uint32_t& out_body_type) noexcept {
    out_body_type = 0u;
    const uintptr_t base = game_image_base();
    if (base == 0u || !ped.valid() || !is_exec_rva(kRvaPedResolve)) {
        return false;
    }
    const uintptr_t cped = seh_resolve_entity(base, kRvaPedResolve, ped);
    uintptr_t mi = 0u;
    uint32_t body_key = 0u;
    if (cped < 0x10000u ||
        !safe_read(cped + 0x20u, mi) || mi < 0x10000u ||
        !safe_read(mi + 0x264u, body_key)) {
        return false;
    }
    out_body_type = (body_key == kPedBodyType0Key) ? 0u : 1u;
    return true;
}

std::vector<LiveOutfitPresetEntry> enumerate_loaded_outfit_presets(size_t max_entries) noexcept {
    std::vector<LiveOutfitPresetEntry> out;
    if (max_entries == 0u) {
        return out;
    }
    const uintptr_t base = game_image_base();
    if (base == 0u) {
        return out;
    }
    uint32_t group_count = 0u;
    uintptr_t groups_ptr = 0u;
    if (!safe_read(base + kRvaPresetOutfitGrpCount, group_count) ||
        group_count == 0u || group_count > 65536u ||
        !safe_read(base + kRvaPresetOutfitGrpPtr, groups_ptr) ||
        groups_ptr < 0x10000u) {
        return out;
    }

    try {
        std::unordered_set<uint32_t> seen;
        seen.reserve(std::min<size_t>(max_entries, 512u));
        for (uint32_t g = 0u; g < group_count && out.size() < max_entries; ++g) {
            const uintptr_t grp = groups_ptr + static_cast<uintptr_t>(g) * 0x210u;
            uint8_t ctrl[16]{};
            if (!safe_read_bytes(grp, ctrl, sizeof(ctrl))) {
                break;
            }
            for (size_t s = 0u; s < 16u && out.size() < max_entries; ++s) {
                if (ctrl[s] >= 0x80u) {
                    continue;
                }
                uint32_t preset_hash = 0u;
                if (!safe_read(grp + 0x10u + s * 0x20u, preset_hash) || preset_hash == 0u) {
                    continue;
                }
                if (!seen.insert(preset_hash).second) {
                    continue;
                }
                LiveOutfitPresetEntry entry{};
                entry.preset_hash = preset_hash;
                entry.label = "Preset " + format_hash32(preset_hash);
                out.push_back(std::move(entry));
            }
        }
        std::sort(out.begin(), out.end(), [](const LiveOutfitPresetEntry& a, const LiveOutfitPresetEntry& b) {
            return a.preset_hash < b.preset_hash;
        });
    } catch (...) {
        out.clear();
    }
    return out;
}

std::vector<LiveWardrobeItemEntry> enumerate_loaded_outfit_items(uint32_t body_type,
                                                                 bool include_kits,
                                                                 size_t max_entries) noexcept {
    std::vector<LiveWardrobeItemEntry> out;
    if (max_entries == 0u || body_type > 1u) {
        return out;
    }
    const uintptr_t base = game_image_base();
    if (base == 0u) {
        return out;
    }

    try {
        std::unordered_set<uint32_t> seen;
        seen.reserve(std::min<size_t>(max_entries, 1024u));

        // 1. Outfit Kits first (each kit recursively expands into a full multi-piece outfit!)
        if (include_kits) {
            uint32_t kit_cat_count = 0u;
            uintptr_t kit_cats_ptr = 0u;
            if (safe_read(base + kRvaOutfitKitCatCount, kit_cat_count) &&
                body_type < kit_cat_count && kit_cat_count <= 4u &&
                safe_read(base + kRvaOutfitKitCatPtr, kit_cats_ptr) &&
                kit_cats_ptr >= 0x10000u) {
                RawOutfitCatalog kcat{};
                if (safe_read(kit_cats_ptr + static_cast<uintptr_t>(body_type) * sizeof(RawOutfitCatalog), kcat) &&
                    kcat.is_ready == 1u &&
                    kcat.swiss_groups >= 0x10000u &&
                    kcat.swiss_groups_n > 0u && kcat.swiss_groups_n <= 65536u &&
                    kcat.dense_array >= 0x10000u && kcat.count > 0u) {
                    const size_t kit_cap = std::min<size_t>(max_entries / 2u + 32u, max_entries);
                    for (uint32_t g = 0u; g < kcat.swiss_groups_n && out.size() < kit_cap; ++g) {
                        const uintptr_t grp = kcat.swiss_groups + static_cast<uintptr_t>(g) * 0xD0u;
                        uint8_t ctrl[16]{};
                        if (!safe_read_bytes(grp, ctrl, sizeof(ctrl))) {
                            break;
                        }
                        for (size_t s = 0u; s < 16u && out.size() < kit_cap; ++s) {
                            if (ctrl[s] >= 0x80u) {
                                continue;
                            }
                            uint32_t slot_pair[2]{};
                            if (!safe_read_bytes(grp + 0x10u + s * 12u, slot_pair, sizeof(slot_pair))) {
                                continue;
                            }
                            const uint32_t kit_hash = slot_pair[0];
                            const uint32_t dense_idx = slot_pair[1];
                            if (kit_hash == 0u || dense_idx >= kcat.count) {
                                continue;
                            }
                            if (!seen.insert(kit_hash).second) {
                                continue;
                            }
                            uint32_t piece_count = 0u;
                            const uintptr_t kit_ptr = kcat.dense_array + static_cast<uintptr_t>(dense_idx) * 0x50u;
                            (void)safe_read(kit_ptr + 0x3Cu, piece_count);

                            LiveWardrobeItemEntry entry{};
                            entry.item_hash = kit_hash;
                            entry.default_variant_hash = 0u;
                            entry.slot_or_tag_hash = 0u;
                            entry.variant_count = static_cast<int32_t>(std::min<uint32_t>(piece_count, 256u));
                            entry.is_kit = true;
                            entry.label = "Kit " + format_hash32(kit_hash) +
                                          (piece_count > 0u ? (" (" + std::to_string(piece_count) + " pcs)") : "");
                            out.push_back(std::move(entry));
                        }
                    }
                }
            }
        }

        // 2. Individual Clothing Items + default variants
        uint32_t item_cat_count = 0u;
        uintptr_t item_cats_ptr = 0u;
        if (safe_read(base + kRvaOutfitItemCatCount, item_cat_count) &&
            body_type < item_cat_count && item_cat_count <= 4u &&
            safe_read(base + kRvaOutfitItemCatPtr, item_cats_ptr) &&
            item_cats_ptr >= 0x10000u) {
            RawOutfitCatalog icat{};
            if (safe_read(item_cats_ptr + static_cast<uintptr_t>(body_type) * sizeof(RawOutfitCatalog), icat) &&
                icat.is_ready == 1u &&
                icat.swiss_groups >= 0x10000u &&
                icat.swiss_groups_n > 0u && icat.swiss_groups_n <= 65536u &&
                icat.dense_array >= 0x10000u && icat.count > 0u) {
                for (uint32_t g = 0u; g < icat.swiss_groups_n && out.size() < max_entries; ++g) {
                    const uintptr_t grp = icat.swiss_groups + static_cast<uintptr_t>(g) * 0xD0u;
                    uint8_t ctrl[16]{};
                    if (!safe_read_bytes(grp, ctrl, sizeof(ctrl))) {
                        break;
                    }
                    for (size_t s = 0u; s < 16u && out.size() < max_entries; ++s) {
                        if (ctrl[s] >= 0x80u) {
                            continue;
                        }
                        uint32_t slot_pair[2]{};
                        if (!safe_read_bytes(grp + 0x10u + s * 12u, slot_pair, sizeof(slot_pair))) {
                            continue;
                        }
                        const uint32_t item_hash = slot_pair[0];
                        const uint32_t dense_idx = slot_pair[1];
                        if (item_hash == 0u || dense_idx >= icat.count) {
                            continue;
                        }
                        if (!seen.insert(item_hash).second) {
                            continue;
                        }
                        const uintptr_t item_ptr = icat.dense_array + static_cast<uintptr_t>(dense_idx) * 0x58u;
                        int32_t var_count = 0;
                        uintptr_t vars_ptr = 0u;
                        uint32_t slot_tag = 0u;
                        (void)safe_read(item_ptr + 0x0Cu, var_count);
                        (void)safe_read(item_ptr + 0x10u, vars_ptr);
                        (void)safe_read(item_ptr + 0x18u, slot_tag);

                        uint32_t default_var = 0u;
                        if (var_count > 0 && var_count <= 256 && vars_ptr >= 0x10000u) {
                            (void)safe_read(vars_ptr, default_var);
                        }

                        LiveWardrobeItemEntry entry{};
                        entry.item_hash = item_hash;
                        entry.default_variant_hash = default_var;
                        entry.slot_or_tag_hash = slot_tag;
                        entry.variant_count = std::max<int32_t>(0, var_count);
                        entry.is_kit = false;
                        entry.label = "Item " + format_hash32(item_hash);
                        out.push_back(std::move(entry));
                    }
                }
            }
        }
    } catch (...) {
        out.clear();
    }
    return out;
}

// ---------------------------------------------------------------------------
// Real Human-Scale Object Spooner (MIT credit: joeplenty/menyoo-dx12)
// ---------------------------------------------------------------------------

std::vector<LiveModelEntry> enumerate_human_scale_props(size_t max_results) noexcept {
    std::vector<LiveModelEntry> out;
    if (max_results == 0u) {
        return out;
    }
    const uintptr_t base = game_image_base();
    if (base == 0u) {
        return out;
    }

    struct PropCandidate {
        uint64_t hash64 = 0u;
        float dx = 0.0f;
        float dy = 0.0f;
        float dz = 0.0f;
        int tier = 2;
        float score = 0.0f;
        bool from_world_pool = false;
        bool is_known = false;
        const char* known_name = "";
    };

    try {
        std::vector<PropCandidate> candidates;
        const size_t fallback_cap = std::max<size_t>(max_results * 2u, 512u);
        candidates.reserve(std::min<size_t>(fallback_cap, 1024u));
        std::unordered_set<uint64_t> seen;
        seen.reserve(std::min<size_t>(fallback_cap, 2048u));
        std::unordered_set<uintptr_t> seen_mi;
        seen_mi.reserve(1024u);

        // Single shared high-resolution QPC hard budget (4 ms total across Pass 1 + Pass 2)
        // plus per-call ReadableRegionCache so scanning never spams VirtualQuery / VAD locks.
#ifdef _WIN32
        LARGE_INTEGER qpc_freq{};
        LARGE_INTEGER qpc_start{};
        QueryPerformanceFrequency(&qpc_freq);
        QueryPerformanceCounter(&qpc_start);
        const int64_t budget_ticks = (qpc_freq.QuadPart > 0) ? ((qpc_freq.QuadPart * 4ll) / 1000ll) : 0ll;
        const int64_t deadline_qpc = qpc_start.QuadPart + budget_ticks;
        auto budget_exceeded = [&]() noexcept -> bool {
            if (budget_ticks <= 0ll) {
                return false;
            }
            LARGE_INTEGER now{};
            QueryPerformanceCounter(&now);
            return now.QuadPart >= deadline_qpc;
        };
#else
        // Same 4 ms budget on the monotonic clock QPC stands for.
        const auto scan_deadline = std::chrono::steady_clock::now() + std::chrono::milliseconds(4);
        auto budget_exceeded = [&]() noexcept -> bool {
            return std::chrono::steady_clock::now() >= scan_deadline;
        };
#endif

        ReadableRegionCache region_cache{};

        auto inspect_model_info = [&](uintptr_t mi, bool from_world_pool) {
            if (!is_canonical_user_ptr(mi) || (mi & 7u) != 0u) {
                return;
            }
            if (!seen_mi.insert(mi).second) {
                return;
            }
            // Single 112-byte read covering [mi+0x30..mi+0x9F]:
            //   +0x30 bmin[4], +0x40 bmax[4], +0x52 flags52, +0x60 model64, +0x99 type_byte.
            alignas(8) uint8_t hdr[0x70]{};
            if (!safe_read_bytes_cached(mi + 0x30u, hdr, sizeof(hdr), region_cache)) {
                return;
            }
            const uint8_t flags52 = hdr[0x52u - 0x30u];
            const uint8_t type_byte = hdr[0x99u - 0x30u];
            if ((type_byte & 0x07u) != 1u) {
                return;
            }
            if (!from_world_pool && (flags52 & 0x02u) == 0u) {
                return;
            }
            uint64_t model64 = 0u;
            std::memcpy(&model64, hdr + (0x60u - 0x30u), sizeof(model64));
            if (model64 == 0u || !seen.insert(model64).second) {
                return;
            }
            float bmin[4]{};
            float bmax[4]{};
            std::memcpy(bmin, hdr + 0x00u, sizeof(bmin));
            std::memcpy(bmax, hdr + 0x10u, sizeof(bmax));
            for (int k = 0; k < 3; ++k) {
                if (!std::isfinite(bmin[k]) || !std::isfinite(bmax[k]) || bmax[k] < bmin[k]) {
                    return;
                }
            }
            const float dx = bmax[0] - bmin[0];
            const float dy = bmax[1] - bmin[1];
            const float dz = bmax[2] - bmin[2];
            int tier = 2;
            float score = 0.0f;
            if (!evaluate_human_scale_prop_aabb(dx, dy, dz, from_world_pool, tier, score)) {
                return;
            }
            const char* known = lookup_known_prop_name(model64);
            PropCandidate cand{};
            cand.hash64 = model64;
            cand.dx = dx;
            cand.dy = dy;
            cand.dz = dz;
            cand.tier = tier;
            cand.score = score;
            cand.from_world_pool = from_world_pool;
            cand.is_known = (known != nullptr && known[0] != '\0');
            cand.known_name = cand.is_known ? known : "";
            candidates.push_back(cand);
        };

        // Pass 1: Live world CObject instances in g_ObjectPool (0x0ABBE2E8).
        // Bulk-reads storage in 256-slot chunks, deduplicates CBaseModelInfo*, and enforces the shared 4ms cap.
        RawVehiclePool obj_pool{};
        if (read_raw_object_pool(base, obj_pool) && obj_pool.stride >= 0x30u && obj_pool.stride <= 0x1000u) {
            std::vector<uint32_t> states(obj_pool.capacity);
            if (safe_read_bytes_cached(obj_pool.slots, states.data(), states.size() * sizeof(uint32_t), region_cache)) {
                constexpr size_t kObjChunkSlots = 256u;
                constexpr uint32_t kMaxPass1Active = 2048u;
                std::vector<uint8_t> obj_chunk(kObjChunkSlots * obj_pool.stride);
                uint32_t pass1_inspected = 0u;

                for (size_t chunk_start = 0u;
                     chunk_start < states.size() &&
                     candidates.size() < fallback_cap &&
                     pass1_inspected < kMaxPass1Active;
                     chunk_start += kObjChunkSlots) {
                    if (budget_exceeded()) {
                        break;
                    }
                    const size_t chunk_count = std::min<size_t>(kObjChunkSlots, states.size() - chunk_start);
                    bool any_active = false;
                    for (size_t j = 0u; j < chunk_count; ++j) {
                        if ((states[chunk_start + j] & obj_pool.mask) == obj_pool.mask) {
                            any_active = true;
                            break;
                        }
                    }
                    if (!any_active) {
                        continue;
                    }
                    const uintptr_t chunk_addr =
                        obj_pool.storage + static_cast<uintptr_t>(chunk_start) * obj_pool.stride;
                    if (!safe_read_bytes_cached(chunk_addr, obj_chunk.data(), chunk_count * obj_pool.stride, region_cache)) {
                        continue;
                    }
                    for (size_t j = 0u;
                         j < chunk_count &&
                         candidates.size() < fallback_cap &&
                         pass1_inspected < kMaxPass1Active;
                         ++j) {
                        if ((states[chunk_start + j] & obj_pool.mask) != obj_pool.mask) {
                            continue;
                        }
                        if ((pass1_inspected & 31u) == 31u && budget_exceeded()) {
                            pass1_inspected = kMaxPass1Active;
                            break;
                        }
                        ++pass1_inspected;
                        const uint8_t* obj_bytes = obj_chunk.data() + j * obj_pool.stride;
                        uintptr_t mi = 0u;
                        uintptr_t draw_handler = 0u;
                        std::memcpy(&mi, obj_bytes + 0x20u, sizeof(mi));
                        std::memcpy(&draw_handler, obj_bytes + 0x28u, sizeof(draw_handler));
                        if (!is_canonical_user_ptr(draw_handler) || (draw_handler & 7u) != 0u) {
                            continue;
                        }
                        inspect_model_info(mi, true);
                    }
                }
            }
        }

        // Pass 2: Fill remaining slots from CModelInfo (type_byte & 7 == 1, 0.25m..12.0m, no >14m shells)
        // only if Pass 1 did not already satisfy max_results and time budget remains.
        if (candidates.size() < max_results && !budget_exceeded()) {
            uintptr_t slot_base = 0u;
            uint32_t stride = 0u;
            uint32_t max_slots = 0u;
            uintptr_t bitmap = 0u;
            if (safe_read(base + kRvaModelSlotArray, slot_base) &&
                safe_read(base + kRvaModelSlotStride, stride) &&
                safe_read(base + kRvaModelMaxSlots, max_slots) &&
                safe_read(base + kRvaModelOccupiedBitmap, bitmap) &&
                is_canonical_user_ptr(slot_base) && stride >= sizeof(uintptr_t) && stride <= 0x1000u &&
                is_canonical_user_ptr(bitmap) && max_slots > 0u && max_slots <= 0x3FFFFFu) {
                const size_t bitmap_bytes = (static_cast<size_t>(max_slots) + 7u) / 8u;
                std::vector<uint8_t> bmp(std::min<size_t>(bitmap_bytes, 512u * 1024u));
                if (!bmp.empty() && safe_read_bytes_cached(bitmap, bmp.data(), bmp.size(), region_cache)) {
                    const uint32_t clamped_slots = static_cast<uint32_t>(
                        std::min<size_t>(max_slots, bmp.size() * 8u));
                    constexpr uint32_t kChunkSlots = 512u;
                    constexpr uint32_t kMaxInspectedModels = 2048u;
                    std::vector<uint8_t> slot_chunk(static_cast<size_t>(kChunkSlots) * stride);
                    uint32_t inspected_models = 0u;

                    for (uint32_t chunk_start = 0u;
                         chunk_start < clamped_slots &&
                         candidates.size() < fallback_cap &&
                         inspected_models < kMaxInspectedModels;
                         chunk_start += kChunkSlots) {
                        if (budget_exceeded()) {
                            break;
                        }
                        const uint32_t chunk_count = std::min<uint32_t>(kChunkSlots, clamped_slots - chunk_start);
                        bool any_set = false;
                        const size_t first_byte = chunk_start >> 3u;
                        const size_t last_byte = (chunk_start + chunk_count - 1u) >> 3u;
                        for (size_t b = first_byte; b <= last_byte; ++b) {
                            if (bmp[b] != 0u) {
                                any_set = true;
                                break;
                            }
                        }
                        if (!any_set) {
                            continue;
                        }
                        const size_t chunk_bytes = static_cast<size_t>(chunk_count) * stride;
                        if (!safe_read_bytes_cached(slot_base + static_cast<uintptr_t>(chunk_start) * stride,
                                                    slot_chunk.data(), chunk_bytes, region_cache)) {
                            continue;
                        }
                        for (uint32_t j = 0u;
                             j < chunk_count &&
                             candidates.size() < fallback_cap &&
                             inspected_models < kMaxInspectedModels;
                             ++j) {
                            const uint32_t s = chunk_start + j;
                            if (((bmp[s >> 3u] >> (s & 7u)) & 1u) == 0u) {
                                continue;
                            }
                            if ((inspected_models & 31u) == 31u && budget_exceeded()) {
                                inspected_models = kMaxInspectedModels;
                                break;
                            }
                            uintptr_t mi = 0u;
                            std::memcpy(&mi, slot_chunk.data() + static_cast<size_t>(j) * stride, sizeof(mi));
                            ++inspected_models;
                            inspect_model_info(mi, false);
                        }
                    }
                }
            }
        }

        std::sort(candidates.begin(), candidates.end(),
                  [](const PropCandidate& a, const PropCandidate& b) {
                      if (a.from_world_pool != b.from_world_pool) {
                          return a.from_world_pool > b.from_world_pool;
                      }
                      if (a.tier != b.tier) {
                          return a.tier < b.tier;
                      }
                      if (a.is_known != b.is_known) {
                          return a.is_known > b.is_known;
                      }
                      if (a.score != b.score) {
                          return a.score > b.score;
                      }
                      return a.hash64 < b.hash64;
                  });

        if (candidates.size() > max_results) {
            candidates.resize(max_results);
        }

        out.reserve(candidates.size());
        for (const auto& c : candidates) {
            char buf[96]{};
            if (c.is_known) {
                std::snprintf(buf, sizeof(buf), "%s [%.1fx%.1fx%.1fm]",
                              c.known_name,
                              static_cast<double>(c.dx),
                              static_cast<double>(c.dy),
                              static_cast<double>(c.dz));
            } else {
                const uint32_t short_id = static_cast<uint32_t>(c.hash64 & 0xFFFFFFFFu);
                std::snprintf(buf, sizeof(buf), "%s [%.1fx%.1fx%.1fm] (0x%08X)",
                              c.from_world_pool ? "World Prop" : "Loaded Prop",
                              static_cast<double>(c.dx),
                              static_cast<double>(c.dy),
                              static_cast<double>(c.dz),
                              short_id);
            }
            LiveModelEntry entry{};
            entry.hash64 = c.hash64;
            entry.is_known = c.is_known;
            entry.label = buf;
            out.push_back(std::move(entry));
        }
    } catch (...) {
        out.clear();
    }
    return out;
}

// ---------------------------------------------------------------------------
// 1.0.2.1 TLS Script-Program Task-Token Async Spawner
// Attribution (MIT License): ACDevkit/Kerosene (src/spawn.cpp) & ACDevkit/ViceHook (src/spawn.cpp).
// ---------------------------------------------------------------------------

namespace {

void assign_diag_reason(std::string* out_reason, std::string_view msg) noexcept {
    if (out_reason == nullptr) {
        return;
    }
    try {
        out_reason->assign(msg.data(), msg.size());
    } catch (...) {
    }
}

uint32_t find_script_task_token_diag(uintptr_t base,
                                     uint64_t type_hash,
                                     int32_t& out_slot,
                                     uintptr_t& out_prog,
                                     uint32_t& out_ranges) noexcept {
    out_slot = -1;
    out_prog = 0u;
    out_ranges = 0u;
    if (base == 0u || type_hash == 0u) {
        return 0u;
    }
    const uintptr_t prog = find_current_script_program(base, out_slot);
    out_prog = prog;
    if (prog == 0u) {
        return 0u;
    }

    uintptr_t tab = 0u;
    uint32_t count = 0u;
    if (!safe_read(prog + 0x148u, tab) || tab < 0x10000u ||
        !safe_read(prog + 0x144u, count) || count == 0u || count > 64u) {
        return 0u;
    }
    out_ranges = count;

    static vise_menu::ScriptTaskTokenCache<16u> s_cache{};
    if (const uint32_t cached = s_cache.lookup(prog, tab, count, type_hash); cached != 0u) {
        return cached;
    }

    // Token numbers are relative to the active program's ranges. A matching
    // type hash in another program's live table cannot validate this token.
    ReadableRegionCache region_cache{};

    struct AbsentScan {
        uintptr_t prog = 0u;
        uintptr_t tab = 0u;
        uint32_t count = 0u;
        uint64_t hash = 0u;
        bool valid = false;
    };
    static AbsentScan s_absent{};
    if (s_absent.valid && s_absent.prog == prog && s_absent.tab == tab &&
        s_absent.count == count && s_absent.hash == type_hash) {
        return 0u;
    }

    struct ScanCursor {
        bool active = false;
        uintptr_t prog = 0u;
        uintptr_t tab = 0u;
        uint32_t count = 0u;
        uint64_t hash = 0u;
        uint32_t range_index = 0u;
        uint32_t next_token = 0u;
        bool token_valid = false;
        bool scan_incomplete = false;
    };
    static ScanCursor s_cursor{};
    if (!s_cursor.active || s_cursor.prog != prog || s_cursor.tab != tab ||
        s_cursor.count != count || s_cursor.hash != type_hash) {
        s_cursor = {};
        s_cursor.active = true;
        s_cursor.prog = prog;
        s_cursor.tab = tab;
        s_cursor.count = count;
        s_cursor.hash = type_hash;
    }

    constexpr uint32_t kRecStride = 136u;
    constexpr uint32_t kBatchCount = 64u;
    static std::array<uint8_t, kBatchCount * kRecStride> buf{};
    uint32_t batches = 0u;
    const uint32_t range_limit = std::min<uint32_t>(count, 64u);

    for (uint32_t i = s_cursor.range_index; i < range_limit; ++i) {
        struct TypeRangeEntry {
            uintptr_t mod;
            uint64_t reserved;
            uint32_t base_token;
            uint32_t end_token;
        };
        static_assert(sizeof(TypeRangeEntry) == 24u);

        TypeRangeEntry e{};
        if (!safe_read_bytes_cached(tab + static_cast<uintptr_t>(i) * sizeof(TypeRangeEntry),
                                    &e, sizeof(e), region_cache)) {
            s_cursor.scan_incomplete = true;
            s_cursor.token_valid = false;
            continue;
        }
        if (e.mod < 0x10000u || e.end_token <= e.base_token ||
            (e.end_token - e.base_token) > 200000u) {
            s_cursor.token_valid = false;
            continue;
        }
        uintptr_t recs = 0u;
        if (!safe_read_bytes_cached(e.mod + 0x30u, &recs, sizeof(recs), region_cache)) {
            s_cursor.scan_incomplete = true;
            s_cursor.token_valid = false;
            continue;
        }
        if (recs < 0x10000u) {
            s_cursor.token_valid = false;
            continue;
        }
        uint32_t first = e.base_token;
        if (s_cursor.token_valid && s_cursor.range_index == i &&
            s_cursor.next_token >= e.base_token && s_cursor.next_token < e.end_token) {
            first = s_cursor.next_token;
        }
        for (; first < e.end_token; first += kBatchCount) {
            if (batches >= vise_menu::kScriptTokenScanBatchesPerCall) {
                s_cursor.range_index = i;
                s_cursor.next_token = first;
                s_cursor.token_valid = true;
                return 0u;
            }
            ++batches;
            const uint32_t n = std::min<uint32_t>(kBatchCount, e.end_token - first);
            const uintptr_t blk =
                recs + static_cast<uintptr_t>(first - e.base_token) * static_cast<uintptr_t>(kRecStride);
            if (!safe_read_bytes_cached(blk, buf.data(), static_cast<size_t>(n) * kRecStride, region_cache)) {
                // Batch may straddle adjacent VirtualQuery regions or hit an unreadable page;
                // fall back to cached per-record hash reads before marking the scan incomplete.
                for (uint32_t t = 0u; t < n; ++t) {
                    uint64_t h = 0u;
                    const uintptr_t hash_addr =
                        blk + static_cast<uintptr_t>(t) * static_cast<uintptr_t>(kRecStride) + 0x10u;
                    if (!safe_read_cached(hash_addr, h, region_cache)) {
                        s_cursor.scan_incomplete = true;
                        continue;
                    }
                    if (h == type_hash) {
                        const uint32_t found = first + t;
                        s_cache.insert(prog, tab, count, type_hash, found);
                        s_cursor = {};
                        s_absent = {};
                        return found;
                    }
                }
                continue;
            }
            for (uint32_t t = 0u; t < n; ++t) {
                uint64_t h = 0u;
                std::memcpy(&h, buf.data() + static_cast<size_t>(t) * kRecStride + 0x10u, sizeof(h));
                if (h == type_hash) {
                    const uint32_t found = first + t;
                    s_cache.insert(prog, tab, count, type_hash, found);
                    s_cursor = {};
                    s_absent = {};
                    return found;
                }
            }
        }
        s_cursor.token_valid = false;
        s_cursor.range_index = i + 1u;
    }
    if (!s_cursor.scan_incomplete) {
        s_absent = AbsentScan{prog, tab, count, type_hash, true};
    }
    s_cursor = {};
    return 0u;
}

constexpr uintptr_t kSharedRuntimeProgramBases[] = {0x550000000ull, 0x548000000ull};

bool looks_like_script_program(uintptr_t prog) noexcept {
    if (prog < 0x10000u || !is_readable_region(prog, 0x150u)) {
        return false;
    }
    uint32_t count = 0u;
    uintptr_t tab = 0u;
    if (!safe_read(prog + 0x144u, count) || count == 0u || count > 512u ||
        !safe_read(prog + 0x148u, tab) || tab < 0x10000u ||
        !is_readable_region(tab, 24u)) {
        return false;
    }
    return true;
}

// Full-pass task token scan for any script program (current or lent), cached including misses.
uint32_t scan_program_task_token(uintptr_t prog, uint64_t type_hash) noexcept {
    if (prog < 0x10000u || type_hash == 0u) {
        return 0u;
    }
    struct TokenEntry {
        uintptr_t prog = 0u;
        uint64_t hash = 0u;
        uint32_t token = 0u;
    };
    static std::vector<TokenEntry> s_known;
    for (const auto& entry : s_known) {
        if (entry.prog == prog && entry.hash == type_hash) {
            return entry.token;
        }
    }

    uintptr_t tab = 0u;
    uint32_t count = 0u;
    if (!safe_read(prog + 0x148u, tab) || tab < 0x10000u ||
        !safe_read(prog + 0x144u, count) || count == 0u || count > 64u) {
        return 0u;
    }

    ReadableRegionCache region_cache{};
    constexpr uint32_t kRecStride = 136u;
    constexpr uint32_t kBatchCount = 128u;
    static std::array<uint8_t, kBatchCount * kRecStride> buf{};
    uint32_t found = 0u;
    bool scan_incomplete = false;

    for (uint32_t i = 0u; i < count && i < 64u && found == 0u; ++i) {
        struct TypeRangeEntry {
            uintptr_t mod;
            uint64_t reserved;
            uint32_t base_token;
            uint32_t end_token;
        };
        static_assert(sizeof(TypeRangeEntry) == 24u);

        TypeRangeEntry e{};
        if (!safe_read_bytes_cached(tab + static_cast<uintptr_t>(i) * sizeof(TypeRangeEntry),
                                    &e, sizeof(e), region_cache)) {
            scan_incomplete = true;
            continue;
        }
        if (e.mod < 0x10000u || e.end_token <= e.base_token ||
            (e.end_token - e.base_token) > 200000u) {
            continue;
        }
        uintptr_t recs = 0u;
        if (!safe_read_bytes_cached(e.mod + 0x30u, &recs, sizeof(recs), region_cache)) {
            scan_incomplete = true;
            continue;
        }
        if (recs < 0x10000u) {
            continue;
        }
        for (uint32_t first = e.base_token; first < e.end_token && found == 0u; first += kBatchCount) {
            const uint32_t n = std::min<uint32_t>(kBatchCount, e.end_token - first);
            const uintptr_t blk =
                recs + static_cast<uintptr_t>(first - e.base_token) * static_cast<uintptr_t>(kRecStride);
            if (!safe_read_bytes_cached(blk, buf.data(), static_cast<size_t>(n) * kRecStride, region_cache)) {
                for (uint32_t t = 0u; t < n; ++t) {
                    uint64_t h = 0u;
                    const uintptr_t hash_addr =
                        blk + static_cast<uintptr_t>(t) * static_cast<uintptr_t>(kRecStride) + 0x10u;
                    if (!safe_read_cached(hash_addr, h, region_cache)) {
                        scan_incomplete = true;
                        continue;
                    }
                    if (h == type_hash) {
                        found = first + t;
                        break;
                    }
                }
                continue;
            }
            for (uint32_t t = 0u; t < n; ++t) {
                uint64_t h = 0u;
                std::memcpy(&h, buf.data() + static_cast<size_t>(t) * kRecStride + 0x10u, sizeof(h));
                if (h == type_hash) {
                    found = first + t;
                    break;
                }
            }
        }
    }

    try {
        if (found != 0u || !scan_incomplete) {
            if (s_known.size() > 256u) {
                s_known.clear();
            }
            s_known.push_back(TokenEntry{prog, type_hash, found});
        }
    } catch (...) {
    }
    return found;
}

// Find an imported or shared runtime script program that owns a token for `type_hash`.
uintptr_t find_lender_program(uintptr_t prog, uint64_t type_hash) noexcept {
    if (prog < 0x10000u || type_hash == 0u) {
        return 0u;
    }
    struct LenderEntry {
        uintptr_t prog = 0u;
        uint64_t hash = 0u;
        uintptr_t lender = 0u;
    };
    static std::vector<LenderEntry> s_known;
    for (const auto& entry : s_known) {
        if (entry.prog == prog && entry.hash == type_hash) {
            return entry.lender;
        }
    }

    uintptr_t found = 0u;
    try {
        std::vector<uintptr_t> seen{prog};
        std::vector<uintptr_t> queue{prog};
        for (size_t qi = 0u; qi < queue.size() && qi < 64u && found == 0u; ++qi) {
            const uintptr_t at = queue[qi];
            uintptr_t tab = 0u;
            uint32_t count = 0u;
            if (!safe_read(at + 0x148u, tab) || tab < 0x10000u ||
                !safe_read(at + 0x144u, count) || count == 0u) {
                continue;
            }
            const uint32_t limit = std::min<uint32_t>(count, 512u);
            for (uint32_t i = 0u; i < limit && found == 0u; ++i) {
                const uintptr_t entry_addr = tab + static_cast<uintptr_t>(i) * 24u;
                if (!is_readable_region(entry_addr, 24u)) {
                    break;
                }
                uintptr_t imp = 0u;
                if (!safe_read(entry_addr, imp) || imp < 0x10000u) {
                    continue;
                }
                if (std::find(seen.begin(), seen.end(), imp) != seen.end() ||
                    !looks_like_script_program(imp)) {
                    continue;
                }
                seen.push_back(imp);
                if (scan_program_task_token(imp, type_hash) != 0u) {
                    found = imp;
                } else {
                    queue.push_back(imp);
                }
            }
        }
    } catch (...) {
    }

    if (found == 0u) {
        for (const uintptr_t candidate : kSharedRuntimeProgramBases) {
            if (candidate != prog && looks_like_script_program(candidate) &&
                scan_program_task_token(candidate, type_hash) != 0u) {
                found = candidate;
                break;
            }
        }
    }

    try {
        if (s_known.size() > 64u) {
            s_known.clear();
        }
        s_known.push_back(LenderEntry{prog, type_hash, found});
    } catch (...) {
    }
    return found;
}

// Temporarily lends another script program to the active thread for one async create native call
// when the current thread's program does not import the required task type. Restores immediately.
struct ProgramLend {
    uintptr_t patch_addr = 0u;
    uint64_t original_value = 0u;

    struct LendPath {
        int32_t first = -1;
        int32_t second = -1;
    };

    bool begin(uintptr_t base, int32_t slot, uintptr_t lender, std::string* out_reason) noexcept {
        if (lender < 0x10000u || slot < 0 || base == 0u) {
            assign_diag_reason(out_reason, "lend_invalid_args");
            return false;
        }
        const uintptr_t blk = read_tls_block(slot);
        uintptr_t ctx = 0u;
        if (blk == 0u || !safe_read(blk + 0x1478u, ctx) || ctx < 0x10000u) {
            assign_diag_reason(out_reason, "lend_no_ctx");
            return false;
        }
        const uintptr_t getter = script_program_getter(base, ctx);
        if (getter == 0u) {
            assign_diag_reason(out_reason, "lend_no_fn4");
            return false;
        }
        auto ask = [&]() noexcept -> uintptr_t { return seh_call_program_getter(getter, ctx); };
        const uintptr_t own = ask();
        if (own < 0x10000u) {
            assign_diag_reason(out_reason, "lend_no_own_prog");
            return false;
        }
        if (own == lender) {
            return true;
        }

        auto try_at = [&](uintptr_t addr) noexcept -> bool {
            uint64_t cur = 0u;
            if (!safe_read(addr, cur) || cur != static_cast<uint64_t>(own)) {
                return false;
            }
            if (!seh_write_u64(addr, static_cast<uint64_t>(lender))) {
                return false;
            }
            if (ask() == lender) {
                patch_addr = addr;
                original_value = cur;
                return true;
            }
            (void)seh_write_u64(addr, cur);
            return false;
        };

        auto candidate_block = [&](int32_t off) noexcept -> uintptr_t {
            uintptr_t p = 0u;
            if (!safe_read(ctx + static_cast<uintptr_t>(off), p) || p < 0x10000u) {
                return 0u;
            }
            if (p == ctx || p == own || (p >= base && game_image().contains(p - base)) ||
                !is_readable_region(p, 0x100u) || looks_like_script_program(p)) {
                return 0u;
            }
            return p;
        };

        static LendPath s_cached_path{};
        if (s_cached_path.first >= 0) {
            if (s_cached_path.second < 0) {
                if (try_at(ctx + static_cast<uintptr_t>(s_cached_path.first))) {
                    return true;
                }
            } else {
                const uintptr_t p = candidate_block(s_cached_path.first);
                if (p != 0u && try_at(p + static_cast<uintptr_t>(s_cached_path.second))) {
                    return true;
                }
            }
        }

        // Check VM current frame pointer ([ctx+0x48]) first, then remaining thread pointers.
        auto probe_block = [&](int32_t first_off) noexcept -> bool {
            const uintptr_t p = candidate_block(first_off);
            if (p == 0u) {
                return false;
            }
            for (int32_t second_off = 0; second_off < 0x100; second_off += 8) {
                if (try_at(p + static_cast<uintptr_t>(second_off))) {
                    s_cached_path = LendPath{first_off, second_off};
                    return true;
                }
            }
            return false;
        };

        if (probe_block(0x48)) {
            return true;
        }
        for (int32_t off = 8; off < 0x100; off += 8) {
            if (off != 0x48 && probe_block(off)) {
                return true;
            }
        }
        for (int32_t off = 8; off < 0x400; off += 8) {
            if (try_at(ctx + static_cast<uintptr_t>(off))) {
                s_cached_path = LendPath{off, -1};
                return true;
            }
        }

        assign_diag_reason(out_reason, "lend_slot_not_found");
        return false;
    }

    ~ProgramLend() noexcept {
        if (patch_addr != 0u) {
            (void)seh_write_u64(patch_addr, original_value);
        }
    }
};

uint32_t resolve_task_token_or_lender(uintptr_t base,
                                      uint64_t type_hash,
                                      int32_t& out_slot,
                                      uintptr_t& out_prog,
                                      uint32_t& out_ranges,
                                      uintptr_t& out_lender) noexcept {
    out_slot = -1;
    out_prog = 0u;
    out_ranges = 0u;
    out_lender = 0u;
    if (base == 0u || type_hash == 0u) {
        return 0u;
    }
    const uintptr_t prog = find_current_script_program(base, out_slot);
    out_prog = prog;
    if (prog == 0u) {
        return 0u;
    }
    (void)safe_read(prog + 0x144u, out_ranges);
    uint32_t token = scan_program_task_token(prog, type_hash);
    if (token != 0u) {
        return token;
    }
    const uintptr_t lender = find_lender_program(prog, type_hash);
    if (lender != 0u) {
        token = scan_program_task_token(lender, type_hash);
        if (token != 0u) {
            out_lender = lender;
            return token;
        }
    }
    return 0u;
}

void format_no_token_reason(std::string* out_reason,
                            int32_t slot,
                            uintptr_t prog,
                            uint32_t ranges) noexcept {
    if (out_reason == nullptr) {
        return;
    }
    if (prog == 0u) {
        assign_diag_reason(out_reason, "no_tls_prog");
        return;
    }
    char buf[96]{};
    std::snprintf(buf, sizeof(buf), "no_task_token(slot=%d,prog=0x%llX,ranges=%u)",
                  static_cast<int>(slot),
                  static_cast<unsigned long long>(prog),
                  static_cast<unsigned>(ranges));
    assign_diag_reason(out_reason, buf);
}

void format_bad_task_ptr_reason(std::string* out_reason, uintptr_t task) noexcept {
    if (out_reason == nullptr) {
        return;
    }
    char buf[48]{};
    std::snprintf(buf, sizeof(buf), "bad_task_ptr(0x%llX)",
                  static_cast<unsigned long long>(task));
    assign_diag_reason(out_reason, buf);
}

} // namespace

bool async_task_spawner_ready() noexcept {
    const uintptr_t base = game_image_base();
    return base != 0u && is_exec_rva(kRvaTaskPin) && is_exec_rva(kRvaTaskUnpin);
}

int32_t current_game_tls_slot() noexcept {
    const uintptr_t base = game_image_base();
    if (base == 0u) {
        return -1;
    }
    int32_t slot = -1;
    (void)find_current_script_program(base, slot);
    return slot;
}

uint32_t find_script_task_token(uint64_t type_hash) noexcept {
    const uintptr_t base = game_image_base();
    int32_t slot = -1;
    uintptr_t prog = 0u;
    uint32_t ranges = 0u;
    return find_script_task_token_diag(base, type_hash, slot, prog, ranges);
}

bool is_transient_task_token_reason(std::string_view reason) noexcept {
    if (reason == "no_tls_prog") {
        return true;
    }
    constexpr std::string_view kNoTokenPrefix = "no_task_token";
    return reason.size() >= kNoTokenPrefix.size() &&
           reason.substr(0u, kNoTokenPrefix.size()) == kNoTokenPrefix;
}

namespace {

bool pin_async_entity_task(uintptr_t base, uintptr_t task, int32_t slot,
                           AsyncEntityTask& out_task, std::string* out_reason) noexcept {
    if (task < 0x10000u || !is_readable_region(task, 0x40u)) {
        format_bad_task_ptr_reason(out_reason, task);
        return false;
    }
    if (!seh_pin_task(base, out_task.holder, task)) {
        assign_diag_reason(out_reason, "pin_failed");
        return false;
    }
    const uint32_t strong = static_cast<uint32_t>(out_task.holder[0]);
    if (strong == 0u) {
        out_task = {};
        assign_diag_reason(out_reason, "zero_strong_handle");
        return false;
    }
    out_task.active = true;
    out_task.strong_handle = strong;
    out_task.tls_slot = (slot >= 0) ? slot : title_tls_slot(base);
    return true;
}

} // namespace

bool submit_vehicle_create_task(const natives::Invoker& inv,
                                uint64_t model,
                                vise::Vec3 pos,
                                float heading_rad,
                                AsyncEntityTask& out_task,
                                std::string* out_reason,
                                bool preset_hash_mode) noexcept {
    if (async_entity_task_pinned(out_task)) {
        assign_diag_reason(out_reason, "holder_still_pinned");
        return false;
    }
    out_task = {};
    assign_diag_reason(out_reason, "");
    if (!inv.ready() || model == 0u || !finite_vec3(pos) || !std::isfinite(heading_rad)) {
        assign_diag_reason(out_reason, "invalid_args");
        return false;
    }
    const uintptr_t base = game_image_base();
    if (base == 0u || !is_exec_rva(kRvaTaskPin) || !is_exec_rva(kRvaTaskUnpin)) {
        assign_diag_reason(out_reason, "task_spawner_unavailable");
        return false;
    }
    int32_t slot = -1;
    uintptr_t prog = 0u;
    uint32_t ranges = 0u;
    uintptr_t lender = 0u;
    const uint32_t token =
        resolve_task_token_or_lender(base, kVehicleTaskTypeHash, slot, prog, ranges, lender);
    if (token == 0u) {
        format_no_token_reason(out_reason, slot, prog, ranges);
        return false;
    }

    auto call = make_vehicle_create_task_call(model, pos, heading_rad, token, preset_hash_mode);
    bool called = false;
    {
        ProgramLend lend{};
        if (lender != 0u && !lend.begin(base, slot, lender, out_reason)) {
            return false;
        }
        called = inv.call_raw(natives::hash::CREATE_VEHICLE_ASYNC, call);
    }
    if (!called) {
        assign_diag_reason(out_reason, "native_call_failed");
        return false;
    }
    const uintptr_t task = static_cast<uintptr_t>(call.return_u64());
    if (!pin_async_entity_task(base, task, slot, out_task, out_reason)) {
        return false;
    }
    out_task.max_frames = 0;
    return true;
}

bool submit_weapon_object_task(const natives::Invoker& inv, uint32_t key,
                               vise::Vec3 pos, float heading_rad,
                               AsyncEntityTask& out_task) noexcept {
    if (async_entity_task_pinned(out_task)) {
        return false;
    }
    out_task = {};
    if (!inv.ready() || key == 0u || !finite_vec3(pos) || !std::isfinite(heading_rad) ||
        !async_task_spawner_ready()) {
        return false;
    }
    const uintptr_t base = game_image_base();
    int32_t slot = -1;
    uintptr_t program = 0u;
    uint32_t ranges = 0u;
    uintptr_t lender = 0u;
    // The standalone weapon callback (0x04AB7510 / 0x04AB8120) writes the
    // same entity result as the object spawner through 0x01F7B090.
    const auto token =
        resolve_task_token_or_lender(base, kObjectTaskTypeHash, slot, program, ranges, lender);
    if (token == 0u) {
        return false;
    }

    auto call = make_weapon_object_task_call(key, pos, heading_rad, token);
    bool called = false;
    {
        ProgramLend lend{};
        if (lender != 0u && !lend.begin(base, slot, lender, nullptr)) {
            return false;
        }
        called = inv.call_raw(vise::natives::WEAPON::_CREATE_WEAPON_OBJECT_ASYNC, call);
    }
    if (!called ||
        !pin_async_entity_task(base, static_cast<uintptr_t>(call.return_u64()), slot, out_task, nullptr)) {
        return false;
    }
    out_task.max_frames = 0;
    return true;
}

bool submit_ped_create_task(const natives::Invoker& inv,
                            uint64_t model64,
                            vise::Vec3 pos,
                            float heading_rad,
                            AsyncEntityTask& out_task,
                            std::string* out_reason) noexcept {
    if (async_entity_task_pinned(out_task)) {
        assign_diag_reason(out_reason, "holder_still_pinned");
        return false;
    }
    out_task = {};
    assign_diag_reason(out_reason, "");
    if (!inv.ready()) {
        assign_diag_reason(out_reason, "invoker_not_ready");
        return false;
    }
    if (model64 == 0u || !finite_vec3(pos) || !std::isfinite(heading_rad)) {
        assign_diag_reason(out_reason, "invalid_args");
        return false;
    }
    const uintptr_t base = game_image_base();
    if (base == 0u) {
        assign_diag_reason(out_reason, "no_img_base");
        return false;
    }
    if (!is_exec_rva(kRvaTaskPin) || !is_exec_rva(kRvaTaskUnpin)) {
        assign_diag_reason(out_reason, "pin_rva_not_exec");
        return false;
    }
    int32_t slot = -1;
    uintptr_t prog = 0u;
    uint32_t ranges = 0u;
    uintptr_t lender = 0u;
    const uint32_t ped_token =
        resolve_task_token_or_lender(base, kPedTaskTypeHash, slot, prog, ranges, lender);
    if (ped_token == 0u) {
        format_no_token_reason(out_reason, slot, prog, ranges);
        return false;
    }

    // PED::_CREATE_PED_OUTFIT_VARIANT (0x84FAC91ED5FE7B56, 14 cells):
    // {model64, pos_lo, pos_hi, heading_rad, 1, 0, 1, 0, 0, uint32_t(-15793149), 1, 0, 0, ped_token}
    vise::NativeCall nc{};
    nc.push_u64(model64);
    nc.push_vec3(pos);
    nc.push_f32(heading_rad);
    nc.push_u64(1u);
    nc.push_u64(0u);
    nc.push_u64(1u);
    nc.push_u64(0u);
    nc.push_u64(0u);
    nc.push_u64(static_cast<uint64_t>(static_cast<uint32_t>(-15793149)));
    nc.push_u64(1u);
    nc.push_u64(0u);
    nc.push_u64(0u);
    nc.push_u64(static_cast<uint64_t>(ped_token));

    bool called = false;
    {
        ProgramLend lend{};
        if (lender != 0u && !lend.begin(base, slot, lender, out_reason)) {
            return false;
        }
        called = inv.call_raw(natives::hash::CREATE_PED_OUTFIT_VARIANT, nc);
    }
    if (!called) {
        assign_diag_reason(out_reason, "native_call_failed");
        return false;
    }
    return pin_async_entity_task(base, static_cast<uintptr_t>(nc.return_u64()), slot, out_task, out_reason);
}

bool submit_object_create_task(const natives::Invoker& inv,
                               uint64_t model64,
                               vise::Vec3 pos,
                               bool dynamic,
                               bool force_object,
                               uint32_t flags,
                               AsyncEntityTask& out_task,
                               std::string* out_reason) noexcept {
    if (async_entity_task_pinned(out_task)) {
        assign_diag_reason(out_reason, "holder_still_pinned");
        return false;
    }
    out_task = {};
    assign_diag_reason(out_reason, "");
    if (!inv.ready()) {
        assign_diag_reason(out_reason, "invoker_not_ready");
        return false;
    }
    if (model64 == 0u || !finite_vec3(pos)) {
        assign_diag_reason(out_reason, "invalid_args");
        return false;
    }
    const uintptr_t base = game_image_base();
    if (base == 0u) {
        assign_diag_reason(out_reason, "no_img_base");
        return false;
    }
    if (!is_exec_rva(kRvaTaskPin) || !is_exec_rva(kRvaTaskUnpin)) {
        assign_diag_reason(out_reason, "pin_rva_not_exec");
        return false;
    }
    int32_t slot = -1;
    uintptr_t prog = 0u;
    uint32_t ranges = 0u;
    uintptr_t lender = 0u;
    const uint32_t obj_token =
        resolve_task_token_or_lender(base, kObjectTaskTypeHash, slot, prog, ranges, lender);
    if (obj_token == 0u) {
        format_no_token_reason(out_reason, slot, prog, ranges);
        return false;
    }

    // OBJECT::CREATE_OBJECT_NO_OFFSET (0xB5D931480F975EE7, 11 cells):
    // {model64, pos_lo, pos_hi, 0 (bNet), 1 (bHost), 0 (unread), dynamic, force_object, flags, 0, obj_token}
    vise::NativeCall nc{};
    nc.push_u64(model64);
    nc.push_vec3(pos);
    nc.push_u64(0u);
    nc.push_u64(1u);
    nc.push_u64(0u);
    nc.push_u64(dynamic ? 1u : 0u);
    nc.push_u64(force_object ? 1u : 0u);
    nc.push_u64(static_cast<uint64_t>(flags));
    nc.push_u64(0u);
    nc.push_u64(static_cast<uint64_t>(obj_token));

    bool called = false;
    {
        ProgramLend lend{};
        if (lender != 0u && !lend.begin(base, slot, lender, out_reason)) {
            return false;
        }
        called = inv.call_raw(natives::hash::CREATE_OBJECT_NO_OFFSET, nc);
    }
    if (!called) {
        assign_diag_reason(out_reason, "native_call_failed");
        return false;
    }
    const uintptr_t task = static_cast<uintptr_t>(nc.return_u64());
    if (task < 0x10000u || !is_readable_region(task, 0x40u)) {
        format_bad_task_ptr_reason(out_reason, task);
        return false;
    }
    if (!seh_pin_task(base, out_task.holder, task)) {
        assign_diag_reason(out_reason, "pin_failed");
        return false;
    }
    const uint32_t strong = static_cast<uint32_t>(out_task.holder[0]);
    if (strong == 0u) {
        out_task = {};
        assign_diag_reason(out_reason, "zero_strong_handle");
        return false;
    }
    out_task.active = true;
    out_task.is_item_task = false;
    out_task.strong_handle = strong;
    out_task.tls_slot = (slot >= 0) ? slot : title_tls_slot(base);
    out_task.frames_polled = 0;
    out_task.max_frames = 300;
    return true;
}

namespace {

bool submit_give_item_task_impl(const natives::Invoker& inv,
                                vise::NativeHandle ped,
                                uint32_t item_hash,
                                int count,
                                uint64_t fit_cell,
                                AsyncEntityTask& out_task,
                                std::string* out_reason) noexcept {
    if (async_entity_task_pinned(out_task)) {
        assign_diag_reason(out_reason, "holder_still_pinned");
        return false;
    }
    out_task = {};
    assign_diag_reason(out_reason, "");
    if (!inv.ready()) {
        assign_diag_reason(out_reason, "invoker_not_ready");
        return false;
    }
    if (!ped.valid() || item_hash == 0u || count <= 0) {
        assign_diag_reason(out_reason, "invalid_args");
        return false;
    }
    const uintptr_t base = game_image_base();
    if (base == 0u) {
        assign_diag_reason(out_reason, "no_img_base");
        return false;
    }
    if (!is_exec_rva(kRvaTaskPin) || !is_exec_rva(kRvaTaskUnpin)) {
        assign_diag_reason(out_reason, "pin_rva_not_exec");
        return false;
    }
    int32_t slot = -1;
    uintptr_t prog = 0u;
    uint32_t ranges = 0u;
    const uint32_t veh_token = find_script_task_token_diag(base, kVehicleTaskTypeHash, slot, prog, ranges);
    if (veh_token == 0u) {
        format_no_token_reason(out_reason, slot, prog, ranges);
        return false;
    }

    // VI_GIVE_ITEM_TO_PED_ASYNC (0xF6B90B9A3B4F8493, 10 cells):
    // {ped.lo, ped.hi, 0, 0, item_hash, (u64(u32(count)) | (0xFFFFFFFFULL<<32)),
    //  (0xE4DF46D5ULL<<32), fit_cell, 0, veh_token}
    vise::NativeCall nc{};
    nc.push_handle(ped);
    nc.push_u64(0u);
    nc.push_u64(0u);
    nc.push_u64(static_cast<uint64_t>(item_hash));
    nc.push_u64(static_cast<uint64_t>(static_cast<uint32_t>(count)) | (0xFFFFFFFFULL << 32u));
    nc.push_u64(0xE4DF46D5ULL << 32u);
    nc.push_u64(fit_cell);
    nc.push_u64(0u);
    nc.push_u64(static_cast<uint64_t>(veh_token));

    if (!inv.call_raw(natives::hash::GIVE_ITEM_TO_PED_ASYNC, nc)) {
        assign_diag_reason(out_reason, "native_call_failed");
        return false;
    }
    const uintptr_t task = static_cast<uintptr_t>(nc.return_u64());
    if (task < 0x10000u || !is_readable_region(task, 0x40u)) {
        format_bad_task_ptr_reason(out_reason, task);
        return false;
    }
    if (!seh_pin_task(base, out_task.holder, task)) {
        out_task = {};
        assign_diag_reason(out_reason, "pin_failed");
        return false;
    }
    const uint32_t strong = static_cast<uint32_t>(out_task.holder[0]);
    out_task.active = true;
    out_task.is_item_task = true;
    out_task.strong_handle = strong; // If 0, poll_async_entity_task completes cleanly on next tick
    out_task.tls_slot = (slot >= 0) ? slot : title_tls_slot(base);
    out_task.frames_polled = 0;
    out_task.max_frames = 90;
    return true;
}

} // namespace

bool submit_give_item_task(const natives::Invoker& inv,
                           vise::NativeHandle ped,
                           uint32_t item_hash,
                           int count,
                           AsyncEntityTask& out_task,
                           std::string* out_reason) noexcept {
    return submit_give_item_task_impl(inv, ped, item_hash, count, 1ULL, out_task, out_reason);
}

bool submit_give_item_task_ex(const natives::Invoker& inv,
                              vise::NativeHandle ped,
                              uint32_t item_hash,
                              int count,
                              GiveItemFit fit_mode,
                              AsyncEntityTask& out_task,
                              std::string* out_reason) noexcept {
    return submit_give_item_task_impl(inv, ped, item_hash, count,
                                      static_cast<uint64_t>(fit_mode), out_task, out_reason);
}

int poll_async_entity_task(AsyncEntityTask& task,
                           vise::NativeHandle& out_handle,
                           bool& out_refused) noexcept {
    out_handle = {};
    out_refused = false;
    if (!task.active) {
        return -1;
    }
    if (task.is_item_task && task.strong_handle == 0u) {
        task.active = false;
        return 1;
    }

    const uintptr_t base = game_image_base();
    if (base == 0u || !is_exec_rva(kRvaTaskUnpin)) {
        if (task.strong_handle != 0u) {
            return 0;
        }
        task.active = false;
        return -1;
    }

    const uintptr_t at = resolve_strong_handle(task.tls_slot, task.strong_handle);
    uint64_t q[8]{};
    if (at >= 0x10000u && safe_read_bytes(at, q, sizeof(q))) {
        const uint32_t status = static_cast<uint32_t>((q[2] >> 16u) & 0xFFu);
        if (status < 5u) {
            if (task.max_frames > 0 && task.frames_polled < task.max_frames) {
                ++task.frames_polled;
            }
            return 0;
        }
        if (!seh_unpin_task(base, task.holder)) {
            return 0;
        }
        task.strong_handle = 0u;
        task.active = false;
        if (task.is_item_task) {
            if (status == 5u) {
                return 1;
            }
            out_refused = true;
            return -1;
        }
        const uint64_t err = q[4];
        const vise::NativeHandle spawned{q[5], q[6]};
        if (status != 5u || err != 0u) {
            out_refused = true;
            return -1;
        }
        out_handle = spawned;
        return out_handle.valid() ? 1 : -1;
    }

    // Unreadable or still running. A saturated frame budget keeps the pin and keeps polling.
    if (task.max_frames > 0 && task.frames_polled < task.max_frames) {
        ++task.frames_polled;
    }
    return 0;
}

namespace {

constexpr std::size_t kMaxRetiredAsyncTasks = 16u;

std::array<AsyncEntityTask, kMaxRetiredAsyncTasks>& retired_async_tasks() noexcept {
    static std::array<AsyncEntityTask, kMaxRetiredAsyncTasks> tasks{};
    return tasks;
}

} // namespace

bool retire_async_entity_task(AsyncEntityTask& task) noexcept {
    if (!async_entity_task_pinned(task)) {
        task = {};
        return true;
    }
    auto& retired = retired_async_tasks();
    for (AsyncEntityTask& slot : retired) {
        if (!slot.active && slot.strong_handle == 0u) {
            slot = task;
            task = {};
            return true;
        }
    }
    return false;
}

void poll_retired_async_tasks(const natives::Invoker& inv) noexcept {
    if (!inv.ready()) {
        return;
    }
    auto& retired = retired_async_tasks();
    for (AsyncEntityTask& slot : retired) {
        if (!slot.active && slot.strong_handle == 0u) {
            continue;
        }
        vise::NativeHandle spawned{};
        bool refused = false;
        const int rc = poll_async_entity_task(slot, spawned, refused);
        (void)refused;
        if (slot.active) {
            continue;
        }
        if (rc > 0 && spawned.valid() && inv.call<bool>(natives::hash::DOES_ENTITY_EXIST, spawned)) {
            inv.call<void>(natives::hash::DELETE_ENTITY_DEFERRED, spawned);
        }
        slot = {};
    }
}

bool has_retired_async_tasks() noexcept {
    const auto& retired = retired_async_tasks();
    for (const AsyncEntityTask& slot : retired) {
        if (async_entity_task_pinned(slot)) {
            return true;
        }
    }
    return false;
}

// ---------------------------------------------------------------------------
// Story Character Inventory Wardrobe (MIT credit: ACDevkit/Kerosene)
// ---------------------------------------------------------------------------

namespace {

constexpr uint64_t kModelJasonHash64 = 0xB7431D4F0C0A634FULL;
constexpr uint64_t kModelLuciaHash64 = 0xA6B910D64A400959ULL;

using wardrobe_logic::is_full_body_wardrobe_category;
using wardrobe_logic::is_top_or_bottom_wardrobe_category;
using wardrobe_logic::wardrobe_category_matches_strip_tag;

bool clear_story_outfit_overrides_for_ped(const natives::Invoker& inv,
                                          vise::NativeHandle ped,
                                          uint32_t char_hash) noexcept {
    bool cleared = false;
    const uint32_t cur_story = inv.call<uint32_t>(natives::hash::PERSCHAR_GET_OUTFIT, char_hash);
    if (cur_story != 0u) {
        inv.call<void>(natives::hash::PERSCHAR_SET_OUTFIT, char_hash, 0u);
        cleared = true;
    }
    if (ped.valid()) {
        const uint32_t cur_ped_outfit = inv.call<uint32_t>(natives::hash::GET_EQUIPPED_OUTFIT_FOR_PED, ped);
        if (cur_ped_outfit != 0u) {
            (void)inv.call<bool>(natives::hash::SET_PRESET_OUTFIT_FOR_PED, ped, 0u);
            cleared = true;
        }
    }
    return cleared;
}

} // namespace

uint32_t resolve_ped_perschar_hash(const natives::Invoker& inv,
                                   vise::NativeHandle ped) noexcept {
    if (!inv.ready()) {
        return 0u;
    }
    if (ped.valid()) {
        const auto pc = inv.call<vise::NativeHandle>(natives::hash::PERSCHAR_GET_INDEX_FROM_PED, ped);
        if (pc.valid()) {
            const uint32_t info_hash = inv.call<uint32_t>(natives::hash::PERSCHAR_GET_INFO_HASH, pc);
            if (info_hash == kPersCharJason || info_hash == kPersCharLucia) {
                return info_hash;
            }
        }
        const uint64_t model = inv.call<uint64_t>(natives::hash::GET_ENTITY_MODEL, ped);
        if (model == kModelLuciaHash64) {
            return kPersCharLucia;
        }
        if (model == kModelJasonHash64) {
            return kPersCharJason;
        }
    }
    return 0u;
}

bool load_player_wardrobe(const natives::Invoker& inv,
                          vise::NativeHandle ped,
                          PlayerWardrobeState& out_state,
                          int want_male) noexcept {
    out_state = {};
    if (!inv.ready() || !ped.valid() || !inv.call<bool>(natives::hash::DOES_ENTITY_EXIST, ped)) {
        return false;
    }
    const int32_t inv_id = inv.call<int32_t>(natives::hash::INVENTORY_GET_INVENTORY_ID_FROM_PED, ped);
    out_state.inventory_id = inv_id;
    if (inv_id == -1 || inv_id == 0) {
        return false;
    }

    alignas(16) uint64_t zero_guid[4]{};
    alignas(16) uint64_t root_guid[4]{};
    if (!inv.call<bool>(natives::hash::INVENTORY_GUID_FROM_ITEM,
                        inv_id,
                        zero_guid,
                        kWardrobeContainerItem,
                        kWardrobeContainerSlot,
                        root_guid)) {
        return false;
    }

    // Walk up to the inventory root.
    WardrobeInvRecord rec{};
    for (int up = 0; up < 8 && inv_get_record(inv, inv_id, root_guid, rec) && rec.has_parent(); ++up) {
        std::memcpy(root_guid, rec.b + 0x14u, 16u);
    }

    bool resolved_is_male = true;
    if (want_male < 0) {
        const uint32_t ch = resolve_ped_perschar_hash(inv, ped);
        resolved_is_male = (ch != kPersCharLucia);
    }

    WardrobeInvRecord root_rec{};
    if (!inv_get_record(inv, inv_id, root_guid, root_rec)) {
        return false;
    }

    try {
        std::vector<PlayerWardrobeState> found;
        const uint32_t root_kids = std::min<uint32_t>(root_rec.child_count(), 64u);
        for (uint32_t i = 0u; i < root_kids; ++i) {
            WardrobeInvRecord char_rec{};
            if (!inv_get_child(inv, inv_id, root_guid, static_cast<int32_t>(i), char_rec) ||
                char_rec.item() != kWardrobeCharacterItem) {
                continue;
            }
            const uint32_t char_kids = std::min<uint32_t>(char_rec.child_count(), 256u);
            for (uint32_t j = 0u; j < char_kids; ++j) {
                WardrobeInvRecord ward_rec{};
                if (!inv_get_child(inv, inv_id, char_rec.guid(), static_cast<int32_t>(j), ward_rec) ||
                    ward_rec.item() != kWardrobeContainerItem) {
                    continue;
                }
                PlayerWardrobeState state{};
                state.inventory_id = inv_id;
                state.character_slot = char_rec.slot();
                std::memcpy(state.wardrobe_guid, ward_rec.b, 16u);
                state.is_male = true;

                const uint32_t ward_kids = std::min<uint32_t>(ward_rec.child_count(), 8192u);
                state.items.reserve(ward_kids);
                for (uint32_t n = 0u; n < ward_kids; ++n) {
                    WardrobeInvRecord item_rec{};
                    if (!inv_get_child(inv, inv_id, ward_rec.guid(), static_cast<int32_t>(n), item_rec)) {
                        continue;
                    }
                    if (item_rec.item() == kWardrobeBodyMaleItem) {
                        state.is_male = true;
                    } else if (item_rec.item() == kWardrobeBodyFemaleItem) {
                        state.is_male = false;
                    }
                    WardrobeOwnedItem owned{};
                    owned.item_hash = item_rec.item();
                    owned.slot_hash = item_rec.slot();
                    owned.worn = item_rec.worn();
                    std::memcpy(owned.guid, item_rec.b, 16u);
                    state.items.push_back(owned);
                }
                found.push_back(std::move(state));
            }
        }
        const auto selected = wardrobe_logic::select_wardrobe_container_index(
            found, want_male, resolved_is_male);
        if (!selected.has_value()) {
            return false;
        }
        out_state = std::move(found[*selected]);
        return true;
    } catch (...) {
        out_state = {};
        return false;
    }
}

int32_t set_wardrobe_guid_equipped(const natives::Invoker& inv,
                                   int32_t inventory_id,
                                   const uint64_t guid[2],
                                   bool equip_on,
                                   uint32_t reason) noexcept {
    if (!inv.ready() || inventory_id == -1 || inventory_id == 0 || guid == nullptr) {
        return 0;
    }
    alignas(16) uint64_t aligned_guid[4]{guid[0], guid[1], 0u, 0u};
    return inv.call<int32_t>(natives::hash::INVENTORY_EQUIP_ITEM_WITH_GUID,
                             inventory_id,
                             aligned_guid,
                             equip_on,
                             reason);
}

bool strip_wardrobe_inventory_slot(const natives::Invoker& inv,
                                   vise::NativeHandle ped,
                                   const PlayerWardrobeState& state,
                                   uint32_t tag_hash,
                                   size_t* out_unequipped,
                                   bool* out_cleared_preset,
                                   bool clear_story_overrides) noexcept {
    if (out_unequipped != nullptr) {
        *out_unequipped = 0u;
    }
    if (out_cleared_preset != nullptr) {
        *out_cleared_preset = false;
    }
    if (!inv.ready() || tag_hash == 0u || state.inventory_id == -1 || state.inventory_id == 0) {
        return false;
    }

    const uint32_t char_hash = state.is_male ? kPersCharJason : kPersCharLucia;
    wardrobe_logic::WardrobeStripPlan plan{};
    try {
        plan = wardrobe_logic::plan_wardrobe_strip(
            state.items,
            tag_hash,
            clear_story_overrides,
            [](uint32_t item_hash) noexcept -> std::optional<uint16_t> {
                const auto* cat = wardrobe_catalog::find_wardrobe_item(item_hash);
                return (cat != nullptr) ? std::optional<uint16_t>(cat->category_idx) : std::nullopt;
            });
    } catch (...) {
        return false;
    }

    size_t unequipped = 0u;
    for (const size_t idx : plan.item_indices) {
        (void)set_wardrobe_guid_equipped(inv, state.inventory_id, state.items[idx].guid, false, 0u);
        ++unequipped;
    }

    bool cleared_preset = false;
    if (plan.should_clear_story_overrides) {
        cleared_preset = clear_story_outfit_overrides_for_ped(inv, ped, char_hash);
    }

    if (out_unequipped != nullptr) {
        *out_unequipped = unequipped;
    }
    if (out_cleared_preset != nullptr) {
        *out_cleared_preset = cleared_preset;
    }
    return (unequipped > 0u) || cleared_preset;
}

namespace {

// 1.0.2.1 MetaPed category hashes (settings.zmt member 6ebbb1f6, joaat of the category name).
// COutfitItem tag records (+0x30, stride 0x18, count u16 at +0x38) are searched by
// MISC::_REMOVE_OUTFIT_COLLECTION_ITEMS_WITH_TAG @ 0x027A4A80. +0x18 is the item's
// default sub-hash (also compared; catalog category_idx is the offline fallback).

constexpr uint32_t kCatFull[] = {
    0xAC82AD6Bu, // fullbody
    0x5E03C64Bu, // proxyfullbody
    0x20AAFA4Du, // altfullbody
    0xE067789Fu, // dress
    0x98647411u, // proxydress
    0xF6DA9DB6u, // altdress
    0x596DBAB8u, // costume
    0x1FA32872u, // swimsuit
    0x12E116B2u, // altswimsuit
    0xDBF778A1u, // proxyswimsuit
};
constexpr uint32_t kCatHat[] = {
    0x9925C067u, // hats
    0x1D79B81Cu, // althats
    0xF9C3EB12u, // proxyhats
    0x119F1244u, // helmets
    0xFC12C26Eu, // althelmets
    0x6AA98185u, // proxyhelmets
};
constexpr uint32_t kCatGlasses[] = {
    0xD49A5421u, // shades
    0xBE054C73u, // altshades
    0x1C1DD8CEu, // proxyshades
    0x7A4CDFC3u, // goggles
    0xBD36AE49u, // altgoggles
    0x3599A872u, // proxygoggles
    natives::joaat32("glasses"), // glasses
};
constexpr uint32_t kCatMask[] = {
    0x7505EF42u, // masks
    0xAD29236Eu, // altmasks
    0xD06BD5B2u, // proxymasks
    0xB8F8D0AEu, // bandanas
    0x2406AF37u, // altbandanas
    0x5519B61Au, // proxybandanas
};
constexpr uint32_t kCatShirt[] = {
    0x1B3E549Cu, // shirts
    0xD0C4E8D3u, // altshirts
    0xC4F25EB5u, // proxyshirts
    0xB7174333u, // tshirts
    0x2530336Du, // alttshirts
    0x1D36A415u, // proxytshirts
    0x3F50F104u, // tanktops
    0xCDC8E407u, // alttanktops
    0xC18815D6u, // proxytanktops
    0x690FFEE0u, // sweatshirts
    0x2CAA4535u, // altsweatshirts
    0x332E92D8u, // proxysweatshirts
    0x70D4BE6Au, // hoodies
    0x0818A780u, // althoodies
    0x7C3C43E7u, // proxyhoodies
    0x34596CE1u, // basetops
    0xB094E700u, // altbasetops
    0x05DCC7A8u, // proxybasetops
    0xA997270Cu, // bras
    0x05028601u, // altbras
    0xF8B760F6u, // proxybras
};
constexpr uint32_t kCatJacket[] = {
    0xB82D0DBAu, // jackets
    0xAD664D61u, // altjackets
    0x53D302D9u, // proxyjackets
    0xE06D30CEu, // coats
    0xECE2D351u, // altcoats
    0x9DEBFCC2u, // proxycoats
    0x485EE834u, // vests
    0x52B16A2Eu, // altvests
    0x995B4F19u, // proxyvests
    0xAC641C9Au, // gilets
    0x69BE105Fu, // altgilets
    0x58FED40Cu, // proxygilets
};
constexpr uint32_t kCatPants[] = {
    0x1D4C528Au, // pants
    0xC9A23663u, // altpants
    0xAED56539u, // proxypants
    0x917311A8u, // shorts
    0x49C12CE0u, // altshorts
    0xF5D208E9u, // proxyshorts
    0xA0E3AB7Fu, // skirts
    0xDAB87ACEu, // altskirts
    0xFC364CF7u, // proxyskirts
    0x4E347DC1u, // basebottoms
    0x6EDE472Eu, // altbasebottoms
    0x121D2B2Bu, // proxybasebottoms
};
constexpr uint32_t kCatShoes[] = {
    0x777EC6EFu, // boots
    0xABDEF141u, // proxyboots
    0xD7C6BADDu, // shoes
    0xC694E875u, // altshoes
    0xF861E7CAu, // proxyshoes
    0x7B420F92u, // socks
    0x0F8C1911u, // altsocks
    0x6034E61Eu, // proxysocks
};
constexpr uint32_t kCatBag[] = {
    0x8D150D40u, // handbags
    0xB699A081u, // althandbags
    0x5FA93914u, // proxyhandbags
    0xA0D27180u, // backpacks
    0x874E227Fu, // altbackpacks
    0x1C25FCFFu, // proxybackpacks
    0xB57E3AA1u, // dufflebags
    0x9B20585Au, // altdufflebags
    0x6A3525F3u, // proxydufflebags
    0xBC87A0F7u, // slings
    0xF8F6EA7Du, // altslings
    0xB6AA477Fu, // proxyslings
    0xEABE0032u, // gloves
    0xBF41715Du, // altgloves
    0x8947A41Cu, // proxygloves
    0xBCC9A791u, // headphones
    0xC721C2ABu, // altheadphones
    0x29972BF5u, // proxyheadphones
    0xF8BB65BEu, // armortorso
    0xD61925EEu, // altarmortorso
    0x67C09EC8u, // proxyarmortorso
    0x8E88BCDEu, // armorleg
    0xF31023B4u, // altarmorleg
    0xD8814344u, // proxyarmorleg
    0x23858DCEu, // armorarm
    0xDF42DDF8u, // altarmorarm
    0x12805080u, // proxyarmorarm
};
constexpr uint32_t kCatJewel[] = {
    0x284F1925u, // necklaces
    0xC9789984u, // altnecklaces
    0x357638EAu, // proxynecklaces
    0x5FC29285u, // neckwear
    0xFE75E818u, // altneckwear
    0xE55253E8u, // proxyneckwear
    0x7FE84E9Eu, // watches
    0xFA35111Fu, // altwatches
    0x5B72184Au, // proxywatches
    0xE42FA6F7u, // bracelets
    0x7939AA29u, // rings
    0x804BC50Du, // altrings
    0x7B434C9Au, // proxyrings
};

struct CatSpan {
    const uint32_t* data;
    uint32_t count;
    bool knock_hat;
    bool knock_glasses;
    bool knock_helmet;
};

bool hash_in_span(uint32_t hash, CatSpan span) noexcept {
    if (hash == 0u || span.data == nullptr) {
        return false;
    }
    for (uint32_t i = 0u; i < span.count; ++i) {
        if (span.data[i] == hash) {
            return true;
        }
    }
    return false;
}

CatSpan categories_for_menu_tag(uint32_t menu_tag) noexcept {
    const uint32_t outfits = natives::joaat32("outfits");
    const uint32_t hats = natives::joaat32("hats");
    const uint32_t eyewear = natives::joaat32("eyewear");
    const uint32_t masks = natives::joaat32("masks");
    const uint32_t shirts = natives::joaat32("shirts_full");
    const uint32_t coats = natives::joaat32("coats");
    const uint32_t pants = natives::joaat32("pants");
    const uint32_t boots = natives::joaat32("boots");
    const uint32_t accessories = natives::joaat32("accessories");
    const uint32_t jewelry = natives::joaat32("jewelry");
    if (menu_tag == outfits) {
        return {kCatFull, static_cast<uint32_t>(sizeof(kCatFull) / sizeof(kCatFull[0])), false, false, false};
    }
    if (menu_tag == hats) {
        return {kCatHat, static_cast<uint32_t>(sizeof(kCatHat) / sizeof(kCatHat[0])), true, false, true};
    }
    if (menu_tag == eyewear) {
        return {kCatGlasses, static_cast<uint32_t>(sizeof(kCatGlasses) / sizeof(kCatGlasses[0])), false, true, false};
    }
    if (menu_tag == masks) {
        return {kCatMask, static_cast<uint32_t>(sizeof(kCatMask) / sizeof(kCatMask[0])), false, false, false};
    }
    if (menu_tag == shirts) {
        return {kCatShirt, static_cast<uint32_t>(sizeof(kCatShirt) / sizeof(kCatShirt[0])), false, false, false};
    }
    if (menu_tag == coats) {
        return {kCatJacket, static_cast<uint32_t>(sizeof(kCatJacket) / sizeof(kCatJacket[0])), false, false, false};
    }
    if (menu_tag == pants) {
        return {kCatPants, static_cast<uint32_t>(sizeof(kCatPants) / sizeof(kCatPants[0])), false, false, false};
    }
    if (menu_tag == boots) {
        return {kCatShoes, static_cast<uint32_t>(sizeof(kCatShoes) / sizeof(kCatShoes[0])), false, false, false};
    }
    if (menu_tag == accessories) {
        return {kCatBag, static_cast<uint32_t>(sizeof(kCatBag) / sizeof(kCatBag[0])), false, false, false};
    }
    if (menu_tag == jewelry) {
        return {kCatJewel, static_cast<uint32_t>(sizeof(kCatJewel) / sizeof(kCatJewel[0])), false, false, false};
    }
    return {nullptr, 0u, false, false, false};
}

void note_slot(OutfitSlotStripResult& result, uint32_t slot_hash) noexcept {
    if (slot_hash == 0u || result.distinct_slot_count >= 8u) {
        return;
    }
    for (uint32_t i = 0u; i < result.distinct_slot_count; ++i) {
        if (result.distinct_slots[i] == slot_hash) {
            return;
        }
    }
    result.distinct_slots[result.distinct_slot_count++] = slot_hash;
}

// COutfitItem fields used by REMOVE_OUTFIT_COLL_ITEMS_WITH_TAG (0x027A4A80):
// slot/category hash at +0x18, tag records at +0x30, tag count u16 at +0x38, tag stride 0x18.
struct OutfitItemMeta {
    uint32_t slot = 0u;
    uintptr_t tag_ptr = 0u;
    uint16_t tag_count = 0u;
};

struct OutfitItemIndex {
    uintptr_t cats_ptr = 0u;
    uint32_t cat_count = 0u;
    std::unordered_map<uint32_t, OutfitItemMeta> by_hash;
};

// One cached walk of the MetaPed item Swiss tables. Groups are contiguous (stride 0xD0,
// 16 slots, ctrl byte >= 0x80 empty, hash+dense index at +0x10 stride 12) so a region
// cache issues a handful of VirtualQuery calls instead of one per slot.
bool ensure_outfit_item_index(OutfitItemIndex& index) noexcept {
    const uintptr_t base = game_image_base();
    if (base == 0u) {
        return false;
    }
    uint32_t cat_count = 0u;
    uintptr_t cats_ptr = 0u;
    if (!safe_read(base + kRvaOutfitItemCatCount, cat_count) || cat_count == 0u || cat_count > 4u ||
        !safe_read(base + kRvaOutfitItemCatPtr, cats_ptr) || cats_ptr < 0x10000u) {
        return false;
    }
    if (index.cats_ptr == cats_ptr && index.cat_count == cat_count && !index.by_hash.empty()) {
        return true;
    }
    try {
        std::unordered_map<uint32_t, OutfitItemMeta> built;
        built.reserve(4096u);
        ReadableRegionCache regions{};
        bool any = false;
        for (uint32_t body = 0u; body < cat_count; ++body) {
            RawOutfitCatalog icat{};
            if (!safe_read(cats_ptr + static_cast<uintptr_t>(body) * sizeof(RawOutfitCatalog), icat) ||
                icat.is_ready != 1u || icat.swiss_groups < 0x10000u || icat.dense_array < 0x10000u ||
                icat.swiss_groups_n == 0u || icat.swiss_groups_n > 65536u || icat.count == 0u) {
                continue;
            }
            any = true;
            for (uint32_t g = 0u; g < icat.swiss_groups_n; ++g) {
                const uintptr_t grp = icat.swiss_groups + static_cast<uintptr_t>(g) * 0xD0u;
                alignas(8) uint8_t raw[0xD0]{};
                if (!safe_read_bytes_cached(grp, raw, sizeof(raw), regions)) {
                    break;
                }
                for (uint32_t s = 0u; s < 16u; ++s) {
                    if (raw[s] >= 0x80u) {
                        continue;
                    }
                    uint32_t hash = 0u;
                    uint32_t dense = 0u;
                    std::memcpy(&hash, raw + 0x10u + s * 12u, sizeof(hash));
                    std::memcpy(&dense, raw + 0x10u + s * 12u + 4u, sizeof(dense));
                    if (hash == 0u || dense >= icat.count || built.find(hash) != built.end()) {
                        continue;
                    }
                    const uintptr_t item_ptr = icat.dense_array + static_cast<uintptr_t>(dense) * 0x58u;
                    alignas(8) uint8_t item[0x40]{};
                    if (!safe_read_bytes_cached(item_ptr, item, sizeof(item), regions)) {
                        continue;
                    }
                    OutfitItemMeta meta{};
                    std::memcpy(&meta.slot, item + 0x18u, sizeof(meta.slot));
                    std::memcpy(&meta.tag_ptr, item + 0x30u, sizeof(meta.tag_ptr));
                    std::memcpy(&meta.tag_count, item + 0x38u, sizeof(meta.tag_count));
                    built.emplace(hash, meta);
                }
            }
        }
        if (!any || built.empty()) {
            return false;
        }
        index.cats_ptr = cats_ptr;
        index.cat_count = cat_count;
        index.by_hash = std::move(built);
        return true;
    } catch (...) {
        index = {};
        return false;
    }
}

bool lookup_outfit_item_slot_and_tags(uint32_t item_hash,
                                      uint32_t& out_slot,
                                      uint32_t* out_tags,
                                      uint32_t& inout_tag_count) noexcept {
    out_slot = 0u;
    if (item_hash == 0u) {
        return false;
    }
    try {
        static OutfitItemIndex index{};
        if (!ensure_outfit_item_index(index)) {
            return false;
        }
        const auto it = index.by_hash.find(item_hash);
        if (it == index.by_hash.end()) {
            return false;
        }
        out_slot = it->second.slot;
        constexpr uint32_t kCap = 8u;
        const uint32_t n = std::min<uint32_t>(it->second.tag_count, kCap);
        if (it->second.tag_ptr >= 0x10000u && n > 0u && out_tags != nullptr) {
            ReadableRegionCache regions{};
            for (uint32_t t = 0u; t < n; ++t) {
                uint32_t tag = 0u;
                if (safe_read_bytes_cached(it->second.tag_ptr + static_cast<uintptr_t>(t) * 0x18u,
                                           &tag, sizeof(tag), regions) &&
                    tag != 0u && inout_tag_count < kCap) {
                    out_tags[inout_tag_count++] = tag;
                }
            }
        }
        return true;
    } catch (...) {
        return false;
    }
}

struct CollectionView {
    uint32_t count = 0u;
    uintptr_t pairs = 0u;
};

struct OutfitPoolRegions {
    uintptr_t base = 0u;
    ReadableRegionCache pool{};
    ReadableRegionCache pairs{};
};

thread_local OutfitPoolRegions g_outfit_pool_regions{};

bool read_collection_pairs(uint32_t coll, CollectionView& out) noexcept {
    out = {};
    const uintptr_t base = game_image_base();
    if (base == 0u || !natives::is_valid_outfit_collection(coll)) {
        return false;
    }
    if (g_outfit_pool_regions.base != base) {
        g_outfit_pool_regions = {};
        g_outfit_pool_regions.base = base;
    }
    uint32_t pool_count = 0u;
    if (!safe_read_cached(base + kRvaOutfitCollectionPool + 0x4u, pool_count, g_outfit_pool_regions.pool)) {
        return false;
    }
    const uint32_t index = coll & 0xFFFFu;
    const uint32_t generation = coll >> 16;
    if (pool_count == 0u || pool_count > 4096u || index >= pool_count) {
        return false;
    }
    const uintptr_t entry = base + kRvaOutfitCollectionPool + 0x8u + static_cast<uintptr_t>(index) * 0x80u;
    alignas(8) uint8_t raw[0x80]{};
    if (!safe_read_bytes_cached(entry, raw, sizeof(raw), g_outfit_pool_regions.pool)) {
        return false;
    }
    uint16_t gen = 0u;
    uint32_t item_count = 0u;
    uintptr_t pairs = 0u;
    std::memcpy(&gen, raw + 0x78u, sizeof(gen));
    const uint8_t ready = raw[0x7Bu];
    if (gen != static_cast<uint16_t>(generation) || ready != 1u) {
        return false;
    }
    std::memcpy(&item_count, raw + 0x4Cu, sizeof(item_count));
    std::memcpy(&pairs, raw + 0x50u, sizeof(pairs));
    // Pair records are 8 bytes (REMOVE_OUTFIT_COLLECTION_ITEM walks [ptr, ptr+count*8)).
    if (item_count > 64u) {
        item_count = 64u;
    }
    if (item_count > 0u && pairs < 0x10000u) {
        return false;
    }
    out.count = item_count;
    out.pairs = pairs;
    return item_count == 0u || pairs >= 0x10000u;
}

// Pool entry is the object 0x02772490 returns. +0x7C/+0x7D arm the 12-byte request
// copied by GET_APPEARANCE (0x02778AA0). +0x7B is only the slot-ready flag.
enum class AppearanceArm : uint8_t { NoPool, NotArmed, Armed };

AppearanceArm read_collection_appearance(uint32_t coll, uint64_t& lo, uint32_t& hi) noexcept {
    lo = 0u;
    hi = 0u;
    const uintptr_t base = game_image_base();
    if (base == 0u || !natives::is_valid_outfit_collection(coll)) {
        return AppearanceArm::NoPool;
    }
    if (g_outfit_pool_regions.base != base) {
        g_outfit_pool_regions = {};
        g_outfit_pool_regions.base = base;
    }
    uint32_t pool_count = 0u;
    if (!safe_read_cached(base + kRvaOutfitCollectionPool + 0x4u, pool_count, g_outfit_pool_regions.pool)) {
        return AppearanceArm::NoPool;
    }
    const uint32_t index = coll & 0xFFFFu;
    const uint32_t generation = coll >> 16;
    if (pool_count == 0u || pool_count > 4096u || index >= pool_count) {
        return AppearanceArm::NoPool;
    }
    const uintptr_t entry = base + kRvaOutfitCollectionPool + 0x8u + static_cast<uintptr_t>(index) * 0x80u;
    alignas(8) uint8_t raw[0x80]{};
    if (!safe_read_bytes_cached(entry, raw, sizeof(raw), g_outfit_pool_regions.pool)) {
        return AppearanceArm::NoPool;
    }
    uint16_t gen = 0u;
    std::memcpy(&gen, raw + 0x78u, sizeof(gen));
    if (gen != static_cast<uint16_t>(generation)) {
        return AppearanceArm::NoPool;
    }
    if (raw[0x7Cu] != 1u || raw[0x7Du] != 1u) {
        return AppearanceArm::NotArmed;
    }
    uint32_t hi32 = 0u;
    std::memcpy(&lo, raw + 0x00u, sizeof(lo));
    std::memcpy(&hi32, raw + 0x08u, sizeof(hi32));
    hi = hi32;
    if (lo == 0u && hi == 0u) {
        return AppearanceArm::NotArmed;
    }
    return AppearanceArm::Armed;
}

struct FilterCount {
    uint64_t ptr = 0u;
    uint32_t count = 0u;
    uint32_t pad = 0u;
};
static_assert(offsetof(FilterCount, count) == 8u, "FILL reads the filter count at +0x8");

bool commit_collection_request(const natives::Invoker& inv, uint32_t coll,
                               uint64_t& lo, uint32_t& hi) noexcept {
    lo = 0u;
    hi = 0u;
    const uintptr_t base = game_image_base();
    if (base != 0u) {
        // Live 1.0.2.1: call RequestOutfitCollection(coll, owner=6, zero32, zero32) directly.
        // Calling FILL_OUTFIT_COLLECTION_WITH_FILTER_ASYNC with token=0/taskType=0 registers
        // a broken script-task completion callback that crashes on the next tick when loaded.
        if (!seh_request_outfit_collection(base, coll)) {
            return false;
        }
    } else {
        // Offline unit-test mock path (no live game image).
        FilterCount sources{};
        FilterCount appearances{};
        (void)inv.call<uint64_t>(
            natives::hash::FILL_OUTFIT_COLLECTION_WITH_FILTER,
            coll,
            &sources,
            &appearances,
            false,
            uint64_t{0},
            int32_t{0});
    }

    vise::NativeCall nc{};
    nc.push_u32(coll);
    const bool native_ok = inv.call_raw(natives::hash::GET_APPEARANCE_OF_OUTFIT_COLLECTION, nc);

    const AppearanceArm arm = read_collection_appearance(coll, lo, hi);
    if (arm == AppearanceArm::NotArmed) {
        // +0x7C/+0x7D clear: GET_APPEARANCE returns the global default, not this collection.
        lo = 0u;
        hi = 0u;
        return false;
    }
    if (arm == AppearanceArm::Armed) {
        return true;
    }
    if (!native_ok) {
        return false;
    }
    lo = nc.return_u64(0);
    if (nc.ctx.return_count >= 2u) {
        hi = static_cast<uint32_t>(nc.return_u64(1));
    }
    return lo != 0u || hi != 0u;
}

} // namespace

OutfitSlotStripResult strip_ped_outfit_slot(const natives::Invoker& inv,
                                            vise::NativeHandle ped,
                                            uint32_t menu_tag_hash) noexcept {
    OutfitSlotStripResult result{};
    result.ped_is_protag = resolve_ped_perschar_hash(inv, ped) != 0u;
    if (!inv.ready() || !ped.valid() || menu_tag_hash == 0u) {
        return result;
    }
    const CatSpan cats = categories_for_menu_tag(menu_tag_hash);
    if (cats.knock_hat || cats.knock_glasses || cats.knock_helmet) {
        natives::knock_off_ped_prop_safe(inv, ped, cats.knock_hat, cats.knock_glasses, cats.knock_helmet);
        result.knocked_props = true;
    }

    const uint32_t coll = inv.call<uint32_t>(natives::hash::REQUEST_OUTFIT_COLLECTION);
    if (!natives::is_valid_outfit_collection(coll)) {
        return result;
    }
    result.collection_ready = true;

    const bool copied = inv.call<bool>(natives::hash::COPY_PED_OUTFIT_TO_COLLECTION, ped, coll);
    uint32_t item_removed = 0u;
    uint32_t tag_removed = 0u;
    if (copied) {
        CollectionView view{};
        if (read_collection_pairs(coll, view)) {
            uint32_t to_remove[64]{};
            uint32_t to_remove_n = 0u;
            const uint32_t n = view.count;
            alignas(8) uint8_t pair_buf[64u * 8u]{};
            const bool pairs_ok = (n == 0u) ||
                safe_read_bytes(view.pairs, pair_buf, static_cast<size_t>(n) * 8u);
            for (uint32_t i = 0u; i < n && pairs_ok; ++i) {
                uint32_t item_hash = 0u;
                std::memcpy(&item_hash, pair_buf + static_cast<size_t>(i) * 8u, sizeof(item_hash));
                if (item_hash == 0u) {
                    continue;
                }
                ++result.inspected;
                uint32_t slot = 0u;
                uint32_t tags[8]{};
                uint32_t tag_n = 0u;
                const bool found = lookup_outfit_item_slot_and_tags(item_hash, slot, tags, tag_n);
                note_slot(result, slot);
                bool match = hash_in_span(slot, cats);
                for (uint32_t t = 0u; t < tag_n && !match; ++t) {
                    note_slot(result, tags[t]);
                    match = hash_in_span(tags[t], cats);
                }
                if (!match) {
                    const auto* cat = wardrobe_catalog::find_wardrobe_item(item_hash);
                    if (cat != nullptr && wardrobe_category_matches_strip_tag(menu_tag_hash, cat->category_idx)) {
                        match = true;
                    }
                }
                (void)found;
                if (match && to_remove_n < 64u) {
                    to_remove[to_remove_n++] = item_hash;
                }
            }
            for (uint32_t k = 0u; k < to_remove_n; ++k) {
                if (inv.call<bool>(natives::hash::REMOVE_OUTFIT_COLLECTION_ITEM, coll, to_remove[k])) {
                    ++item_removed;
                }
            }
        }
        if (cats.data != nullptr) {
            for (uint32_t i = 0u; i < cats.count; ++i) {
                if (inv.call<bool>(natives::hash::REMOVE_OUTFIT_COLL_ITEMS_WITH_TAG, coll, cats.data[i])) {
                    ++tag_removed;
                }
            }
        }
    }

    result.removed = item_removed + tag_removed;
    if (result.removed == 0u) {
        inv.call<void>(natives::hash::RELEASE_OUTFIT_COLLECTION, coll);
        return result;
    }

    uint64_t req_lo = 0u;
    uint32_t req_hi = 0u;
    if (!commit_collection_request(inv, coll, req_lo, req_hi)) {
        inv.call<void>(natives::hash::RELEASE_OUTFIT_COLLECTION, coll);
        return result;
    }

    // Keep `coll` alive. RELEASE_OUTFIT_COLLECTION -> 0x027724C0 clears +0x7C and
    // frees the request before HAS_OUTFIT_REQUEST_LOADED / APPLY can run.
    result.collection = coll;
    result.request_lo = req_lo;
    result.request_hi = req_hi;
    result.request_pending = true;
    (void)ped;
    return result;
}

bool clear_story_outfit_overrides(const natives::Invoker& inv,
                                  vise::NativeHandle ped,
                                  uint32_t char_hash) noexcept {
    if (!inv.ready() || char_hash == 0u) {
        return false;
    }
    return clear_story_outfit_overrides_for_ped(inv, ped, char_hash);
}

bool read_live_ped_outfit_items(const natives::Invoker& inv,
                                vise::NativeHandle ped,
                                std::vector<uint32_t>& out_items) {
    out_items.clear();
    if (!inv.ready() || !ped.valid() || game_image_base() == 0u) {
        return false;
    }
    if (!inv.call<bool>(natives::hash::DOES_ENTITY_EXIST, ped)) {
        return false;
    }
    const uint32_t coll = inv.call<uint32_t>(natives::hash::REQUEST_OUTFIT_COLLECTION);
    if (!natives::is_valid_outfit_collection(coll)) {
        return false;
    }
    bool ok = false;
    if (inv.call<bool>(natives::hash::COPY_PED_OUTFIT_TO_COLLECTION, ped, coll)) {
        CollectionView view{};
        if (read_collection_pairs(coll, view)) {
            ok = true;
            const uint32_t n = view.count;
            if (n > 0u) {
                alignas(8) uint8_t pair_buf[64u * 8u]{};
                if (safe_read_bytes_cached(view.pairs, pair_buf, static_cast<size_t>(n) * 8u,
                                           g_outfit_pool_regions.pairs)) {
                    out_items.reserve(n);
                    for (uint32_t i = 0u; i < n; ++i) {
                        uint32_t item_hash = 0u;
                        std::memcpy(&item_hash, pair_buf + static_cast<size_t>(i) * 8u, sizeof(item_hash));
                        if (item_hash != 0u) {
                            out_items.push_back(item_hash);
                        }
                    }
                }
            }
        }
    }
    inv.call<void>(natives::hash::RELEASE_OUTFIT_COLLECTION, coll);
    return ok;
}

bool remove_ped_metaped_categories(const natives::Invoker& inv,
                                   vise::NativeHandle ped,
                                   const uint32_t* categories,
                                   size_t count,
                                   std::string* out_reason) noexcept {
    assign_diag_reason(out_reason, "");
    if (!inv.ready() || !ped.valid() || categories == nullptr || count == 0u) {
        assign_diag_reason(out_reason, "invalid_args");
        return false;
    }
    const uintptr_t base = game_image_base();
    if (base == 0u) {
        assign_diag_reason(out_reason, "no_img_base");
        return false;
    }
    static std::atomic<int> s_remove_ready{0}; // 0 unchecked, 1 ok, -1 bad/faulted
    int ready = s_remove_ready.load(std::memory_order_acquire);
    if (ready == 0) {
        ready = verify_metaped_remove_prologues(base) ? 1 : -1;
        s_remove_ready.store(ready, std::memory_order_release);
    }
    if (ready < 0) {
        assign_diag_reason(out_reason, "prologue_mismatch");
        return false;
    }
    if (!inv.call<bool>(natives::hash::DOES_ENTITY_EXIST, ped)) {
        assign_diag_reason(out_reason, "ped_missing");
        return false;
    }
    const uintptr_t cped = seh_resolve_entity(base, kRvaPedResolve, ped);
    if (cped < 0x10000u) {
        assign_diag_reason(out_reason, "ped_resolve_failed");
        return false;
    }
    const uint32_t clamped_count = static_cast<uint32_t>(std::min<size_t>(count, 128u));
    if (!seh_metaped_remove_categories(base, cped, categories, clamped_count)) {
        s_remove_ready.store(-1, std::memory_order_release);
        assign_diag_reason(out_reason, "seh_fault");
        return false;
    }
    return true;
}

bool dress_ped_live_items(const natives::Invoker& inv,
                          vise::NativeHandle ped,
                          const uint32_t* item_hashes,
                          size_t count,
                          std::string* out_reason,
                          uint32_t* out_last_fill_rc) noexcept {
    assign_diag_reason(out_reason, "");
    if (out_last_fill_rc != nullptr) {
        *out_last_fill_rc = 0u;
    }
    if (!inv.ready() || !ped.valid()) {
        assign_diag_reason(out_reason, "invalid_args");
        return false;
    }
    const uintptr_t base = game_image_base();
    if (base == 0u) {
        assign_diag_reason(out_reason, "no_img_base");
        return false;
    }
    static std::atomic<int> s_dress_ready{0}; // 0 unchecked, 1 ok, -1 bad/faulted
    int ready = s_dress_ready.load(std::memory_order_acquire);
    if (ready == 0) {
        ready = verify_live_dress_prologues(base) ? 1 : -1;
        s_dress_ready.store(ready, std::memory_order_release);
    }
    if (ready < 0) {
        assign_diag_reason(out_reason, "prologue_mismatch");
        return false;
    }
    if (!inv.call<bool>(natives::hash::DOES_ENTITY_EXIST, ped)) {
        assign_diag_reason(out_reason, "ped_missing");
        return false;
    }
    const uintptr_t cped = seh_resolve_entity(base, kRvaPedResolve, ped);
    if (cped < 0x10000u) {
        assign_diag_reason(out_reason, "ped_resolve_failed");
        return false;
    }
    uint32_t pairs[128u * 2u]{};
    uint32_t pair_n = 0u;
    if (item_hashes != nullptr && count > 0u) {
        const size_t limit = std::min<size_t>(count, 128u);
        for (size_t i = 0u; i < limit; ++i) {
            if (item_hashes[i] == 0u) {
                continue;
            }
            pairs[pair_n * 2u] = item_hashes[i];
            pairs[pair_n * 2u + 1u] = 0u;
            ++pair_n;
        }
    }
    int step = 0;
    uint32_t last_fill_rc = 0u;
    const int rc = seh_dress_ped_live(
        base, cped, (pair_n > 0u) ? pairs : nullptr, pair_n, &step, &last_fill_rc);
    if (out_last_fill_rc != nullptr) {
        *out_last_fill_rc = last_fill_rc;
    }
    if (rc < 0) {
        s_dress_ready.store(-1, std::memory_order_release);
        char buf[48]{};
        std::snprintf(buf, sizeof(buf), "seh_fault_step_%d", step);
        assign_diag_reason(out_reason, buf);
        return false;
    }
    if (rc == 0) {
        char buf[48]{};
        std::snprintf(buf, sizeof(buf), "failed_step_%d", step);
        assign_diag_reason(out_reason, buf);
        return false;
    }
    return true;
}

WardrobeEquipStatus equip_wardrobe_inventory_item(const natives::Invoker& inv,
                                                  vise::NativeHandle ped,
                                                  const PlayerWardrobeState& state,
                                                  uint32_t item_hash,
                                                  bool equip_on,
                                                  AsyncEntityTask& out_give_task,
                                                  std::string* out_reason) noexcept {
    if (async_entity_task_pinned(out_give_task)) {
        assign_diag_reason(out_reason, "holder_still_pinned");
        return WardrobeEquipStatus::Failed;
    }
    out_give_task = {};
    assign_diag_reason(out_reason, "");
    if (!inv.ready() || item_hash == 0u || state.inventory_id == -1 || state.inventory_id == 0) {
        assign_diag_reason(out_reason, "invalid_args");
        return WardrobeEquipStatus::Failed;
    }

    const uint32_t char_hash = state.is_male ? kPersCharJason : kPersCharLucia;

    const WardrobeOwnedItem* owned = state.find_owned(item_hash);
    if (equip_on) {
        if (owned != nullptr) {
            // Unequip conflicting worn items (same category, same non-zero inventory slot,
            // or full-body outfits vs separate tops/bottoms) so slots swap cleanly.
            const auto* target_cat = wardrobe_catalog::find_wardrobe_item(item_hash);
            const bool target_full_body =
                (target_cat != nullptr) && is_full_body_wardrobe_category(target_cat->category_idx);
            const bool target_top_or_bottom =
                (target_cat != nullptr) && is_top_or_bottom_wardrobe_category(target_cat->category_idx);

            for (const auto& existing : state.items) {
                if (!existing.worn || existing.item_hash == item_hash) {
                    continue;
                }
                if (existing.item_hash == kWardrobeBodyMaleItem ||
                    existing.item_hash == kWardrobeBodyFemaleItem) {
                    continue;
                }
                bool conflict = false;
                if (owned->slot_hash != 0u && existing.slot_hash == owned->slot_hash) {
                    conflict = true;
                }
                const auto* existing_cat = wardrobe_catalog::find_wardrobe_item(existing.item_hash);
                if (!conflict && target_cat != nullptr && existing_cat != nullptr) {
                    if (existing_cat->category_idx == target_cat->category_idx) {
                        conflict = true;
                    } else if (target_top_or_bottom && is_full_body_wardrobe_category(existing_cat->category_idx)) {
                        conflict = true;
                    } else if (target_full_body &&
                               (is_top_or_bottom_wardrobe_category(existing_cat->category_idx) ||
                                is_full_body_wardrobe_category(existing_cat->category_idx))) {
                        conflict = true;
                    }
                }
                if (conflict) {
                    (void)set_wardrobe_guid_equipped(inv, state.inventory_id, existing.guid, false, 0u);
                }
            }
            if (!owned->worn) {
                (void)set_wardrobe_guid_equipped(inv, state.inventory_id, owned->guid, true, 0u);
            }
            (void)clear_story_outfit_overrides_for_ped(inv, ped, char_hash);
            return WardrobeEquipStatus::EquippedImmediately;
        }
        if (!ped.valid()) {
            assign_diag_reason(out_reason, "invalid_ped");
            return WardrobeEquipStatus::Failed;
        }
        if (submit_give_item_task(inv, ped, item_hash, 1, out_give_task, out_reason)) {
            return WardrobeEquipStatus::EnqueuedGiveItem;
        }
        return WardrobeEquipStatus::Failed;
    }

    // Unequip requested.
    if (owned == nullptr || !owned->worn) {
        return WardrobeEquipStatus::NotWorn;
    }
    (void)set_wardrobe_guid_equipped(inv, state.inventory_id, owned->guid, false, 0u);
    (void)clear_story_outfit_overrides_for_ped(inv, ped, char_hash);
    return WardrobeEquipStatus::EquippedImmediately;
}

// ---------------------------------------------------------------------------
// 1.0.2.1 Engine-Native First-Person Camera View Mode Controller
// Attribution (MIT License): ACDevkit/Kerosene (src/firstperson.cpp) &
// ChuangHoward902/first-person-native.
// ---------------------------------------------------------------------------

namespace {

struct FpSig {
    uintptr_t rva;
    uint8_t len;
    uint8_t bytes[24];
};

constexpr FpSig kFpSigs[] = {
    // mov rcx, rsi; call +0xFC87BC94 (-> 0xAA00F0); mov rcx, rsi
    {kFpCallSiteRva - 3u, 11u, {0x48, 0x89, 0xF1, 0xE8, 0x94, 0xBC, 0x87, 0xFC, 0x48, 0x89, 0xF1}},
    // push rsi/rdi/rbx; sub rsp, 20h; mov rsi, rcx; mov ecx, [rcx+0A4h]; mov ebx, [rsi+0A8h]
    {kFpSwitchRva, 22u, {0x56, 0x57, 0x53, 0x48, 0x83, 0xEC, 0x20, 0x48, 0x89, 0xCE, 0x8B, 0x89, 0xA4, 0x00, 0x00, 0x00,
                         0x8B, 0x9E, 0xA8, 0x00, 0x00, 0x00}},
    // cmp dword ptr [rsi+98h], 2
    {kFpSwitchRva + 0x41u, 7u, {0x83, 0xBE, 0x98, 0x00, 0x00, 0x00, 0x02}},
};

struct FirstPersonWin32Backend {
    int32_t orig_rel = 0;
    uintptr_t base = 0u;
    uint8_t* stub = nullptr; // Allocated near game image; intentionally never freed to avoid dangling call
#if !defined(_WIN32) || defined(PENGVIN_NATIVE)
    // PengVIn's near stubs are read-execute, so the captured component lives here and the
    // stub stores through an absolute address instead of into its own page at +0x40.
    alignas(8) uint64_t captured = 0u;
#endif
};

FirstPersonWin32Backend g_fp_backend{};
FirstPersonController g_fp{};

#if !defined(_WIN32) || defined(PENGVIN_NATIVE)
// The call-site rel32 is live code: PengVIn's patch_live swaps it when it still holds the
// bytes just read, and keeps the instruction cache coherent (no FlushInstructionCache).
bool seh_fp_write_rel32(uintptr_t addr, int32_t rel) noexcept {
    int32_t current = 0;
    if (!safe_read(addr, current)) {
        return false;
    }
    if (current == rel) {
        return true;
    }
    return platform::patch_code(addr, &current, &rel, sizeof(rel));
}

bool seh_fp_write_i32(uintptr_t addr, int32_t val) noexcept {
    return safe_write(addr, val);
}

bool fp_build_stub(FirstPersonWin32Backend& backend) noexcept {
    if (backend.stub != nullptr) {
        return true;
    }
    // push rax; mov rax, &backend.captured; mov [rax], rcx; pop rax; jmp qword ptr [rip+0]; dq target
    uint8_t code[29] = {
        0x50,
        0x48, 0xB8, 0, 0, 0, 0, 0, 0, 0, 0,
        0x48, 0x89, 0x08,
        0x58,
        0xFF, 0x25, 0x00, 0x00, 0x00, 0x00,
        0, 0, 0, 0, 0, 0, 0, 0,
    };
    const uint64_t slot_va = static_cast<uint64_t>(reinterpret_cast<uintptr_t>(&backend.captured));
    const uint64_t switch_va = static_cast<uint64_t>(backend.base + kFpSwitchRva);
    std::memcpy(code + 3, &slot_va, sizeof(slot_va));
    std::memcpy(code + 21, &switch_va, sizeof(switch_va));
    backend.captured = 0u;
    backend.stub = reinterpret_cast<uint8_t*>(platform::alloc_near_stub(code, sizeof(code)));
    return backend.stub != nullptr;
}

std::atomic_ref<uint64_t> fp_slot_ptr(const FirstPersonWin32Backend& backend) noexcept {
    return std::atomic_ref<uint64_t>(const_cast<uint64_t&>(backend.captured));
}
#else
bool seh_fp_write_rel32(uintptr_t addr, int32_t rel) noexcept {
    void* target = reinterpret_cast<void*>(addr);
    DWORD old_prot = 0u;
    if (!VirtualProtect(target, 4u, PAGE_EXECUTE_READWRITE, &old_prot)) {
        return false;
    }
    bool ok = true;
#if defined(_MSC_VER)
    __try {
        *static_cast<volatile int32_t*>(target) = rel;
    } __except (EXCEPTION_EXECUTE_HANDLER) {
        ok = false;
    }
#else
    *static_cast<volatile int32_t*>(target) = rel;
#endif
    DWORD tmp = 0u;
    VirtualProtect(target, 4u, old_prot, &tmp);
    FlushInstructionCache(GetCurrentProcess(), target, 4u);
    return ok;
}

bool seh_fp_write_i32(uintptr_t addr, int32_t val) noexcept {
#if defined(_MSC_VER)
    __try {
        *reinterpret_cast<volatile int32_t*>(addr) = val;
        return true;
    } __except (EXCEPTION_EXECUTE_HANDLER) {
        return false;
    }
#else
    *reinterpret_cast<volatile int32_t*>(addr) = val;
    return true;
#endif
}

uint8_t* fp_alloc_near(uintptr_t target_addr) noexcept {
    SYSTEM_INFO si{};
    GetSystemInfo(&si);
    const uintptr_t gran = si.dwAllocationGranularity ? static_cast<uintptr_t>(si.dwAllocationGranularity) : 0x10000u;
    const uintptr_t max_delta = 0x7FF00000u;
    const uintptr_t lo = (target_addr > max_delta) ? (target_addr - max_delta) : gran;
    const uintptr_t hi = (target_addr <= std::numeric_limits<uintptr_t>::max() - max_delta)
                             ? (target_addr + max_delta)
                             : std::numeric_limits<uintptr_t>::max();
    const auto align_up = [gran](uintptr_t v) noexcept -> uintptr_t {
        return (v + (gran - 1u)) & ~(gran - 1u);
    };

    // Walk regions by mbi.RegionSize (O(regions) instead of 65k 64 KiB probes).
    uintptr_t cursor = align_up(target_addr);
    while (cursor < hi) {
        MEMORY_BASIC_INFORMATION mbi{};
        if (VirtualQuery(reinterpret_cast<const void*>(cursor), &mbi, sizeof(mbi)) == 0u) {
            break;
        }
        const uintptr_t reg_base = reinterpret_cast<uintptr_t>(mbi.BaseAddress);
        const uintptr_t reg_end = reg_base + mbi.RegionSize;
        if (mbi.State == MEM_FREE) {
            const uintptr_t cand = align_up(std::max(reg_base, cursor));
            if (cand >= lo && cand < hi && cand + 0x1000u <= reg_end) {
                void* p = VirtualAlloc(reinterpret_cast<void*>(cand), 0x1000u,
                                       MEM_RESERVE | MEM_COMMIT, PAGE_EXECUTE_READWRITE);
                if (p != nullptr) {
                    return static_cast<uint8_t*>(p);
                }
            }
        }
        if (reg_end <= cursor) {
            break;
        }
        cursor = align_up(reg_end);
    }

    uintptr_t down = (target_addr > gran) ? ((target_addr - gran) & ~(gran - 1u)) : 0u;
    while (down >= lo) {
        MEMORY_BASIC_INFORMATION mbi{};
        if (VirtualQuery(reinterpret_cast<const void*>(down), &mbi, sizeof(mbi)) == 0u) {
            break;
        }
        const uintptr_t reg_base = reinterpret_cast<uintptr_t>(mbi.BaseAddress);
        const uintptr_t reg_end = reg_base + mbi.RegionSize;
        if (mbi.State == MEM_FREE) {
            const uintptr_t upper = std::min(down, (reg_end >= 0x1000u) ? ((reg_end - 0x1000u) & ~(gran - 1u)) : 0u);
            if (upper >= reg_base && upper >= lo && upper < hi) {
                void* p = VirtualAlloc(reinterpret_cast<void*>(upper), 0x1000u,
                                       MEM_RESERVE | MEM_COMMIT, PAGE_EXECUTE_READWRITE);
                if (p != nullptr) {
                    return static_cast<uint8_t*>(p);
                }
            }
        }
        if (reg_base < lo + gran) {
            break;
        }
        down = (reg_base - gran) & ~(gran - 1u);
    }
    return nullptr;
}

bool fp_build_stub(FirstPersonWin32Backend& backend) noexcept {
    if (backend.stub != nullptr) {
        return true;
    }
    backend.stub = fp_alloc_near(backend.base + kFpCallSiteRva);
    if (backend.stub == nullptr) {
        return false;
    }
    // mov [rip+0x39], rcx (stores rcx into stub+0x40); jmp qword ptr [rip+0]; dq target
    static constexpr uint8_t kStubCode[] = {
        0x48, 0x89, 0x0D, 0x39, 0x00, 0x00, 0x00,
        0xFF, 0x25, 0x00, 0x00, 0x00, 0x00,
    };
    std::memcpy(backend.stub, kStubCode, sizeof(kStubCode));
    const uint64_t switch_va = static_cast<uint64_t>(backend.base + kFpSwitchRva);
    std::memcpy(backend.stub + sizeof(kStubCode), &switch_va, sizeof(switch_va));
    std::memset(backend.stub + 0x40u, 0, 8u);
    FlushInstructionCache(GetCurrentProcess(), backend.stub, 0x48u);
    return true;
}

std::atomic_ref<uint64_t> fp_slot_ptr(const FirstPersonWin32Backend& backend) noexcept {
    return std::atomic_ref<uint64_t>(*reinterpret_cast<uint64_t*>(backend.stub + 0x40u));
}
#endif

bool fp_win32_verify_binary(void* ctx, uintptr_t* out_base, const char** out_why) noexcept {
    auto& backend = *static_cast<FirstPersonWin32Backend*>(ctx);
    backend.base = game_image_base();
    if (backend.base == 0u) {
        *out_why = "VI 1.0.2.1 image not mapped";
        return false;
    }
    for (const auto& sig : kFpSigs) {
        uint8_t buf[24]{};
        if (!safe_read_bytes(backend.base + sig.rva, buf, sig.len) ||
            std::memcmp(buf, sig.bytes, sig.len) != 0) {
            *out_why = (sig.rva == kFpCallSiteRva - 3u)
                ? "camera call site already modified by another plugin"
                : "camera code signature mismatch";
            return false;
        }
    }
    uint64_t slot5 = 0u;
    if (!safe_read(backend.base + kFpVtableRva + 5u * 8u, slot5) ||
        slot5 != static_cast<uint64_t>(backend.base + kFpUpdateRva)) {
        *out_why = "camera component vtable mismatch";
        return false;
    }
    if (!safe_read(backend.base + kFpCallSiteRva + 1u, backend.orig_rel)) {
        *out_why = "unable to read original camera call offset";
        return false;
    }
    *out_base = backend.base;
    *out_why = "";
    return true;
}

bool fp_win32_arm_hook(void* ctx, const char** out_why) noexcept {
    auto& backend = *static_cast<FirstPersonWin32Backend*>(ctx);
    if (!fp_build_stub(backend)) {
        *out_why = "no free page near game image for camera stub";
        return false;
    }
    const int64_t rel = static_cast<int64_t>(reinterpret_cast<uintptr_t>(backend.stub)) -
                        static_cast<int64_t>(backend.base + kFpCallSiteRva + 5u);
    if (rel < INT32_MIN || rel > INT32_MAX) {
        *out_why = "camera capture stub out of rel32 range";
        return false;
    }
    fp_slot_ptr(backend).store(0u, std::memory_order_release);
    if (!seh_fp_write_rel32(backend.base + kFpCallSiteRva + 1u, static_cast<int32_t>(rel))) {
        *out_why = "camera call site not writable";
        return false;
    }
    return true;
}

bool fp_win32_disarm_hook(void* ctx) noexcept {
    auto& backend = *static_cast<FirstPersonWin32Backend*>(ctx);
    return seh_fp_write_rel32(backend.base + kFpCallSiteRva + 1u, backend.orig_rel);
}

uintptr_t fp_win32_read_captured_component(void* ctx) noexcept {
    const auto& backend = *static_cast<const FirstPersonWin32Backend*>(ctx);
    if (backend.stub == nullptr) {
        return 0u;
    }
    return static_cast<uintptr_t>(fp_slot_ptr(backend).load(std::memory_order_acquire));
}

thread_local ReadableRegionCache g_fp_read_region{};

bool fp_win32_read_u64(void* /*ctx*/, uintptr_t addr, uint64_t& out) noexcept {
    return safe_read_cached(addr, out, g_fp_read_region);
}

bool fp_win32_read_i32(void* /*ctx*/, uintptr_t addr, int32_t& out) noexcept {
    return safe_read_cached(addr, out, g_fp_read_region);
}

bool fp_win32_write_i32(void* /*ctx*/, uintptr_t addr, int32_t val) noexcept {
    return seh_fp_write_i32(addr, val);
}

FirstPersonControllerOps fp_win32_ops() noexcept {
    FirstPersonControllerOps ops{};
    ops.ctx = &g_fp_backend;
    ops.verify_binary = &fp_win32_verify_binary;
    ops.arm_hook = &fp_win32_arm_hook;
    ops.disarm_hook = &fp_win32_disarm_hook;
    ops.read_captured_component = &fp_win32_read_captured_component;
    ops.read_u64 = &fp_win32_read_u64;
    ops.read_i32 = &fp_win32_read_i32;
    ops.write_i32 = &fp_win32_write_i32;
    return ops;
}

} // namespace

bool firstperson_native_supported(std::string* out_why) noexcept {
    const auto ops = fp_win32_ops();
    const bool ok = g_fp.supported(ops);
    if (out_why != nullptr) {
        try {
            *out_why = ok ? std::string() : std::string(g_fp.why ? g_fp.why : "");
        } catch (...) {
        }
    }
    return ok;
}

void firstperson_native_tick(bool want_on, bool paused, double now_seconds) noexcept {
    g_fp.tick(want_on, paused, now_seconds, fp_win32_ops());
}

bool firstperson_native_busy() noexcept {
    // put_back / disarm / finish_restore are no-ops unless one of these is set.
    // component stays non-zero after a clean off, so treating it as busy kept
    // the native tick alive for the rest of the session.
    return !g_fp.faulted && g_fp.check_state > 0 &&
           (g_fp.patched || g_fp.applied || g_fp.restoring);
}

void firstperson_native_shutdown() noexcept {
    g_fp.shutdown(fp_win32_ops());
}

int firstperson_native_mode() noexcept {
    return g_fp.mode(fp_win32_ops());
}

const char* firstperson_native_status(bool want_on,
                                      bool paused_freecam,
                                      bool paused_vehicle) noexcept {
    return g_fp.status(want_on, paused_freecam, paused_vehicle, fp_win32_ops());
}

} // namespace vise_menu::scarlett
