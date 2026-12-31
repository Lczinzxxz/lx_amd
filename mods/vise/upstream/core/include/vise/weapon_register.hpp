#pragma once

// Standalone weapons and weaponspecs registered at runtime (VI 1.0.2.1).
//
// A stock weapon is two rows: a CWeaponInfo entry in the weapon catalog
// (key = weapon_* hash) and a weaponspec entry in the weaponspec catalog
// (key = weaponspec_* hash, which is also the ITEMDATABASE item hash and the
// label key). Both catalogs are offset tables over the game's item database
// base:
//
//   catalog A  *(image + 0x0A922FC0)  capacity +0x10, count +0x14, offsets +0x18
//   catalog B  *(image + 0x0AAE38B8)  same header layout
//   entries    db_base + u32 offset,  db_base = *(image + 0x0AB83EC0)
//              key +0x20, valid byte +0x19 (1), needs-build byte +0x1A (0)
//   A entry    0xA0 bytes, +0x28 -> CWeaponInfo info object
//   B entry    0x40 bytes, +0x28 -> its base A entry (weapon hash at +0x20)
//
// Registering a weapon clones the template's A and B rows, points the cloned
// B row at the cloned A row, publishes both offset tables in sorted key order,
// and lets the host clone the template's item info/UI data (name text, icon
// key in raw records) for the new item hash. The template's descrip tors,
// stats and model data stay shared and read-only; every hash-keyed row is new,
// so IS_WEAPON_VALID, grant/equip, the wheel/inventory item and native world
// drops all see the new weapon as itself.
//
// Callers run on the game script thread inside a fault guard. Allocations come
// from the host (the game allocator live); the new entries live at
// db_base + u32 offset. Stock bytes are never changed. The original catalog
// headers are restored when the registry releases.

#include <vise.h>

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

#define VISE_WEAPON_API_VERSION 1u

typedef struct vise_weapon_register_v1 {
    uint32_t size;              /* sizeof(vise_weapon_register_v1) */
    uint32_t weapon_hash;       /* required new weapon hash (CWeaponInfo key) */
    uint32_t spec_hash;         /* required new weaponspec/item hash; 0 uses weapon_hash */
    uint32_t template_hash;     /* required stock weapon or weaponspec hash to clone */
    uint32_t template_spec_hash;/* optional stock weaponspec hash when template_hash is a weapon */
    uint32_t flags;             /* reserved, must be 0 */
    const char* label;          /* optional UTF-8 display name; empty/null keeps the template name */
    const char* icon_name;      /* optional new icon texture name; MM3-64 key of the name */
    const char* template_icon_name; /* optional stock icon texture name to swap inside UI records */
    uint64_t icon_key;          /* optional explicit 64-bit icon key when icon_name is null */
    uint64_t template_icon_key; /* optional explicit 64-bit stock icon key */
} vise_weapon_register_v1;

typedef struct vise_weapon_info_v1 {
    uint32_t size;
    uint32_t weapon_hash;
    uint32_t spec_hash;
    uint32_t template_weapon_hash;
    uint32_t template_spec_hash;
    uint32_t label_text;        /* text hash served for the item name label, 0 when label empty */
    uint64_t icon_key;          /* new icon texture key, 0 when the template icon is kept */
    uint64_t template_icon_key; /* stock icon key found/replaced, 0 when none */
    uint32_t icon_swapped;      /* number of 8-byte stock icon keys replaced in item UI raw records */
    uint32_t droppable;         /* 1: the weapon drops natively as itself (new spec/weapon hash) */
    const char* label;          /* registry-owned; stable for the life of the registry; may be null */
    const char* icon_name;      /* registry-owned; stable for the life of the registry; may be null */
} vise_weapon_info_v1;

typedef struct vise_weapon_api_v1 {
    uint32_t size;
    uint32_t version; /* VISE_WEAPON_API_VERSION */
    void* ctx;

    vise_status_t (VISE_CALL* register_weapon)(
        void* ctx,
        const vise_weapon_register_v1* request,
        vise_weapon_info_v1* out);

    int32_t (VISE_CALL* is_registered)(void* ctx, uint32_t weapon_or_spec_hash);

    uint32_t (VISE_CALL* registered_count)(void* ctx);

    /* Writes min(cap, registered) records. cap 0 sets *out_count = 0 and does not read out.
       Each out[i].size must be >= sizeof(vise_weapon_info_v1) for i in [0, cap). */
    vise_status_t (VISE_CALL* list_registered)(
        void* ctx,
        vise_weapon_info_v1* out,
        uint32_t cap,
        uint32_t* out_count);

    int32_t (VISE_CALL* is_available)(void* ctx);
} vise_weapon_api_v1;

#ifdef __cplusplus
}
#endif

#ifdef __cplusplus

#include <array>
#include <cstddef>
#include <cstdint>
#include <memory>
#include <mutex>
#include <vector>

static_assert(sizeof(void*) == 8u, "vise_weapon_api_v1 is a 64-bit table");
static_assert(offsetof(vise_weapon_register_v1, spec_hash) == 8u);
static_assert(offsetof(vise_weapon_register_v1, template_hash) == 12u);
static_assert(offsetof(vise_weapon_register_v1, template_spec_hash) == 16u);
static_assert(offsetof(vise_weapon_register_v1, flags) == 20u);
static_assert(offsetof(vise_weapon_register_v1, label) == 24u);
static_assert(offsetof(vise_weapon_register_v1, icon_name) == 32u);
static_assert(offsetof(vise_weapon_register_v1, template_icon_name) == 40u);
static_assert(offsetof(vise_weapon_register_v1, icon_key) == 48u);
static_assert(offsetof(vise_weapon_register_v1, template_icon_key) == 56u);
static_assert(sizeof(vise_weapon_register_v1) == 64u);
static_assert(offsetof(vise_weapon_info_v1, icon_key) == 24u);
static_assert(offsetof(vise_weapon_info_v1, template_icon_key) == 32u);
static_assert(offsetof(vise_weapon_info_v1, icon_swapped) == 40u);
static_assert(offsetof(vise_weapon_info_v1, droppable) == 44u);
static_assert(offsetof(vise_weapon_info_v1, label) == 48u);
static_assert(offsetof(vise_weapon_info_v1, icon_name) == 56u);
static_assert(sizeof(vise_weapon_info_v1) == 64u);
static_assert(offsetof(vise_weapon_api_v1, register_weapon) == 16u);
static_assert(offsetof(vise_weapon_api_v1, is_registered) == 24u);
static_assert(offsetof(vise_weapon_api_v1, registered_count) == 32u);
static_assert(offsetof(vise_weapon_api_v1, list_registered) == 40u);
static_assert(offsetof(vise_weapon_api_v1, is_available) == 48u);
static_assert(sizeof(vise_weapon_api_v1) == 56u);

namespace vise::core {

inline constexpr uint32_t kWeaponCatalogRva = 0x0A922FC0u;     // CWeaponInfo catalog pointer
inline constexpr uint32_t kWeaponSpecCatalogRva = 0x0AAE38B8u; // weaponspec catalog pointer
inline constexpr uint32_t kWeaponDbBaseRva = 0x0AB83EC0u;      // item DB base for entry offsets

inline constexpr uint32_t kWeaponEntrySize = 0xA0u;
inline constexpr uint32_t kWeaponSpecEntrySize = 0x40u;
inline constexpr uint16_t kWeaponEntryKey = 0x20u;
inline constexpr uint16_t kWeaponEntryValid = 0x19u;
inline constexpr uint16_t kWeaponEntryNeedsBuild = 0x1Au;
inline constexpr uint16_t kWeaponEntryInfo = 0x28u;

inline constexpr uint32_t kWeaponCatalogCapacity = 0x10u;
inline constexpr uint32_t kWeaponCatalogCount = 0x14u;
inline constexpr uint32_t kWeaponCatalogOffsets = 0x18u;
inline constexpr uint16_t kWeaponCatalogSorted = 0x20u;
inline constexpr uint16_t kWeaponCatalogDirty = 0x21u;
inline constexpr uint16_t kWeaponCatalogNeedsSort = 0x22u;
inline constexpr uint16_t kWeaponCatalogNeedsClean = 0x24u;

inline constexpr uint32_t kWeaponMaxCatalogRows = 4096u;
inline constexpr uint32_t kWeaponMaxCustom = 32u;

// Natural layout of the 1.0.2.1 catalog object (first 0x28 bytes).
struct WeaponCatalogHeader {
    uint64_t vtable;
    uint32_t tag;
    uint32_t reserved;
    uint32_t capacity;
    uint32_t count;
    uint64_t offsets;
    uint8_t sorted;
    uint8_t dirty;
    uint8_t needs_sort;
    uint8_t reserved2;
    uint8_t needs_clean;
    uint8_t pad[3];
};
static_assert(offsetof(WeaponCatalogHeader, capacity) == kWeaponCatalogCapacity);
static_assert(offsetof(WeaponCatalogHeader, count) == kWeaponCatalogCount);
static_assert(offsetof(WeaponCatalogHeader, offsets) == kWeaponCatalogOffsets);
static_assert(offsetof(WeaponCatalogHeader, sorted) == kWeaponCatalogSorted);
static_assert(offsetof(WeaponCatalogHeader, dirty) == kWeaponCatalogDirty);
static_assert(offsetof(WeaponCatalogHeader, needs_sort) == kWeaponCatalogNeedsSort);
static_assert(offsetof(WeaponCatalogHeader, needs_clean) == kWeaponCatalogNeedsClean);

// Low 64 bits of MurmurHash3 x64-128 (seed 0) of the lower-cased name with
// '\' folded to '/', the key stock textures and icons use.
[[nodiscard]] uint64_t weapon_mm3_64(const char* name) noexcept;

// Replaces every 8-byte value equal to `from` with `to` at 8-byte offsets in
// `data` (item UI raw records are 0x18-byte records, so every 64-bit field is
// 8-byte aligned). Returns the number of replacements.
[[nodiscard]] uint32_t weapon_replace_u64(uint8_t* data, size_t size, uint64_t from,
                                          uint64_t to) noexcept;

struct WeaponRegisterRequest {
    uint32_t weapon_hash = 0;
    uint32_t spec_hash = 0;
    uint32_t template_hash = 0;
    uint32_t template_spec_hash = 0;
    uint32_t flags = 0;
    const char* label = nullptr;
    const char* icon_name = nullptr;
    const char* template_icon_name = nullptr;
    uint64_t icon_key = 0;
    uint64_t template_icon_key = 0;
};

struct WeaponItemHookRequest {
    uint32_t item_hash = 0;         // new weaponspec/item hash
    uint32_t template_item_hash = 0;// template weaponspec/item hash
    const char* label = nullptr;    // display name, nullable
    const char* icon_name = nullptr; // icon texture name, nullable
    uint64_t icon_key = 0;          // new icon key, 0 = keep
    uint64_t template_icon_key = 0; // stock icon key to swap, 0 = none
    uint32_t weapon_hash = 0;       // new weapon catalog hash (0x0A922FC0)
    uint32_t template_weapon_hash = 0; // stock weapon catalog hash (fallback ITEMDATABASE key)
};

struct WeaponItemHookResult {
    uint32_t label_text = 0;   // text hash holding the display label, 0 when none
    uint32_t icon_swapped = 0; // raw-record icon key replacements
    uint32_t label_served = 0; // 1 when the title's label lookup was already given words
};

using WeaponItemHookFn = vise_status_t (*)(void* user, const WeaponItemHookRequest& request,
                                           WeaponItemHookResult& result) noexcept;
using WeaponAllocFn = void* (*)(void* user, size_t size) noexcept;

struct WeaponTablesView {
    uint8_t* db_base = nullptr;
    WeaponCatalogHeader* weapon_header = nullptr;
    WeaponCatalogHeader* spec_header = nullptr;
    WeaponAllocFn alloc = nullptr;
    void* alloc_user = nullptr;
    WeaponItemHookFn item_hook = nullptr;
    void* item_user = nullptr;
};

struct WeaponInfoRecord {
    uint32_t weapon_hash = 0;
    uint32_t spec_hash = 0;
    uint32_t template_weapon_hash = 0;
    uint32_t template_spec_hash = 0;
    uint32_t label_text = 0;
    uint64_t icon_key = 0;
    uint64_t template_icon_key = 0;
    uint32_t icon_swapped = 0;
    uint32_t droppable = 1;
    const char* label = nullptr;    // borrowed, stable for the life of the registry
    const char* icon_name = nullptr; // borrowed, stable for the life of the registry
};

// Offline/live cloner. `register_weapon` locks; the host fault boundary calls
// enter / register_entered / leave so a fault cannot leave the mutex taken.
class WeaponRegistry {
public:
    WeaponRegistry() = default;
    ~WeaponRegistry();

    WeaponRegistry(const WeaponRegistry&) = delete;
    WeaponRegistry& operator=(const WeaponRegistry&) = delete;

    [[nodiscard]] vise_status_t register_weapon(WeaponTablesView& view,
                                                const WeaponRegisterRequest& request,
                                                WeaponInfoRecord& out) noexcept;

    [[nodiscard]] bool enter() noexcept;
    void leave() noexcept;
    [[nodiscard]] vise_status_t register_entered(WeaponTablesView& view,
                                                 const WeaponRegisterRequest& request,
                                                 WeaponInfoRecord& out) noexcept;
    // Puts back every captured header that still points at a buffer this
    // registry published; a header the game replaced is left alone.
    void restore_entered(WeaponTablesView& view) noexcept;
    void release() noexcept;

    [[nodiscard]] bool is_registered(uint32_t weapon_or_spec_hash) const noexcept;
    [[nodiscard]] uint32_t registered_count() const noexcept;
    [[nodiscard]] vise_status_t list_registered(WeaponInfoRecord* out, uint32_t cap,
                                                uint32_t* out_count) const noexcept;

private:
    struct CatalogSnapshot {
        WeaponCatalogHeader* header = nullptr;
        uint64_t original_offsets = 0;
        uint32_t original_capacity = 0;
        uint32_t original_count = 0;
        uint8_t original_sorted = 0;
        uint8_t original_dirty = 0;
        uint8_t original_needs_sort = 0;
        bool captured = false;
        std::vector<uint64_t> published_offsets;
    };

    struct Entry {
        WeaponInfoRecord info{};
        std::unique_ptr<char[]> label;
        std::unique_ptr<char[]> icon_name;
    };

    void restore_catalog(CatalogSnapshot& snapshot) noexcept;
    void clear_registrations() noexcept;

    // Recursive: a script tick holds this lock and then calls list_registered,
    // which locks again. Queries from another thread wait instead of racing.
    mutable std::recursive_mutex mutex_;
    std::array<Entry, kWeaponMaxCustom> entries_{};
    uint32_t count_ = 0;
    CatalogSnapshot weapon_catalog_{};
    CatalogSnapshot spec_catalog_{};
};

} // namespace vise::core

#endif
