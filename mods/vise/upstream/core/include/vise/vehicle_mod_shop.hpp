#pragma once

// Read-only CModKitInfo / g_ModKitCatalog inspection (VI 1.0.2.1).
//
// The native shop walks groups on the fitted kit. This reader copies kit hash,
// group index, slot hashes, item hashes, and category hashes. It does not
// write the catalog, grow a vector, or call the script-heap enumerators.
//
// Layout is the one in docs/re-deep/player-swap-and-mods-1.0.2.1.md §2.2–2.6
// and the matching vehicle_mod_system.component_offsets object. Slot and item
// accessors 0x0073B020 and 0x009672D0 are not called, so this file does not
// pin prologues for them.

#include <cstddef>
#include <cstdint>
#include <vector>

namespace vise::core {

inline constexpr uint32_t kGameImageSize_1_0_2_1 = 0x0B06D000u;
inline constexpr uint32_t kGameCoffTimestamp_1_0_2_1 = 0x6AF783D4u;

inline constexpr uint32_t kItemDatabaseBaseRva = 0x0AB83EC0u;
inline constexpr uint32_t kModKitCatalogRva = 0x0A922F20u;
inline constexpr uint32_t kModItemCatalogRva = 0x0AB83EB8u;

inline constexpr uint32_t kCatalogCapacityOffset = 0x10u;
inline constexpr uint32_t kCatalogCountOffset = 0x14u;
inline constexpr uint32_t kCatalogOffsetsOffset = 0x18u;
inline constexpr uint32_t kCatalogSortedOffset = 0x20u;
inline constexpr uint32_t kCatalogDirtyOffset = 0x21u;

inline constexpr uint32_t kCatalogEntryValidOffset = 0x19u;
inline constexpr uint32_t kCatalogEntryKeyOffset = 0x20u;

inline constexpr uint32_t kModKitGroupCountOffset = 0x4Cu;
inline constexpr uint32_t kModKitGroupsOffset = 0x50u;

inline constexpr uint32_t kModGroupSlotHolderOffset = 0x10u;
inline constexpr uint32_t kSlotHolderCapacityOffset = 0x10u;
inline constexpr uint32_t kSlotHolderCountOffset = 0x14u;
inline constexpr uint32_t kSlotHolderHashesOffset = 0x18u;

inline constexpr uint32_t kModGroupItemCapacityOffset = 0x28u;
inline constexpr uint32_t kModGroupItemCountOffset = 0x2Cu;
inline constexpr uint32_t kModGroupItemsOffset = 0x30u;

inline constexpr uint32_t kModItemMetaOffset = 0x10u;
inline constexpr uint32_t kModItemValidOffset = 0x19u;
inline constexpr uint32_t kModItemHashOffset = 0x20u;
inline constexpr uint32_t kModItemMetaSlotOffset = 0x0Cu;
inline constexpr uint32_t kModItemMetaCategoryOffset = 0x18u;

inline constexpr uint32_t kFittedModKitHashOffset = 0x2E0u;

// Same ceilings as the §2.6 enumerator. A larger count is treated as corrupt.
inline constexpr uint32_t kModKitMaxGroups = 256u;
inline constexpr uint32_t kModKitMaxSlotsPerGroup = 256u;
inline constexpr uint32_t kModKitMaxItemsPerGroup = 1024u;
inline constexpr uint32_t kModKitMaxCatalogEntries = 1u << 20;

inline constexpr std::size_t kModKitObserveRingDepth = 32u;

// False rejects the range. Null means the bytes are already trusted.
using ModKitReadableFn = bool (*)(const void* bytes, std::size_t size, void* user) noexcept;

struct ModKitGroupRecord {
    uint32_t group_index = 0;
    uint32_t item_count = 0;
    std::vector<uint32_t> slot_hashes;
    std::vector<uint32_t> item_hashes;
    std::vector<uint32_t> category_hashes;
};

struct ModKitObservation {
    uint32_t kit_hash = 0;
    std::vector<ModKitGroupRecord> groups;
};

struct ModKitCatalogView {
    const void* catalog = nullptr;
    std::uintptr_t database_base = 0;
    ModKitReadableFn readable = nullptr;
    void* readable_user = nullptr;
};

// image_size and coff_timestamp must both match 1.0.2.1. On success, view.catalog
// is the CItemCatalogIndex and view.database_base is g_ItemDatabaseBase.
bool bind_mod_kit_catalog(const void* image_base,
                          uint32_t image_size,
                          uint32_t coff_timestamp,
                          ModKitReadableFn readable,
                          void* readable_user,
                          ModKitCatalogView& view) noexcept;

// Reads fittedModKitHash at mod_component+0x2E0. Does not call CVehicleECS_C1E.
bool read_fitted_mod_kit_hash(const void* mod_component,
                              ModKitReadableFn readable,
                              void* readable_user,
                              uint32_t& kit_hash) noexcept;

// Finds kit_hash in g_ModKitCatalog and copies groups. Invalid kit or item rows
// (valid byte != 1) are skipped. Returns false when the walk cannot be trusted.
bool observe_mod_kit(const ModKitCatalogView& view,
                     uint32_t kit_hash,
                     ModKitObservation& out) noexcept;

// Newest-window ring. push drops the oldest record once depth is 32.
class ModKitObservationRing {
public:
    void clear() noexcept;
    bool push(ModKitObservation record) noexcept;
    std::size_t size() const noexcept;
    uint64_t latest_sequence() const noexcept;
    // index 0 is the oldest retained record.
    bool at(std::size_t index, ModKitObservation& out, uint64_t& sequence) const;

private:
    struct Slot {
        uint64_t sequence = 0;
        ModKitObservation record;
    };

    Slot slots_[kModKitObserveRingDepth]{};
    std::size_t head_ = 0;
    std::size_t count_ = 0;
    uint64_t sequence_ = 0;
};

} // namespace vise::core
