#include <vise/vehicle_mod_shop.hpp>

#include <cstring>
#include <limits>

namespace vise::core {
namespace {

constexpr std::uintptr_t kMinPointer = 0x10000u;

bool readable_range(const ModKitCatalogView& view, const void* bytes, std::size_t size) noexcept
{
    if (bytes == nullptr || size == 0u)
        return false;
    if (reinterpret_cast<std::uintptr_t>(bytes) < kMinPointer)
        return false;
    if (view.readable != nullptr && !view.readable(bytes, size, view.readable_user))
        return false;
    return true;
}

bool read_raw(const ModKitCatalogView& view, const void* src, void* dst, std::size_t size) noexcept
{
    if (!readable_range(view, src, size))
        return false;
    std::memcpy(dst, src, size);
    return true;
}

bool read_u8(const ModKitCatalogView& view, const void* base, uint32_t offset, uint8_t& out) noexcept
{
    const auto* address = static_cast<const uint8_t*>(base) + offset;
    return read_raw(view, address, &out, sizeof(out));
}

bool read_u32(const ModKitCatalogView& view, const void* base, uint32_t offset, uint32_t& out) noexcept
{
    const auto* address = static_cast<const uint8_t*>(base) + offset;
    return read_raw(view, address, &out, sizeof(out));
}

bool read_ptr(const ModKitCatalogView& view, const void* base, uint32_t offset, const void*& out) noexcept
{
    std::uint64_t bits = 0;
    const auto* address = static_cast<const uint8_t*>(base) + offset;
    if (!read_raw(view, address, &bits, sizeof(bits)))
        return false;
    out = reinterpret_cast<const void*>(static_cast<std::uintptr_t>(bits));
    return true;
}

bool entry_address(std::uintptr_t database_base, uint32_t delta, const void*& out) noexcept
{
    out = nullptr;
    if (delta == 0u || database_base < kMinPointer)
        return true;
    if (delta > std::numeric_limits<std::uintptr_t>::max() - database_base)
        return false;
    out = reinterpret_cast<const void*>(database_base + delta);
    return true;
}

bool read_entry_key(const ModKitCatalogView& view, const void* entry, uint32_t& key, uint8_t& valid,
                    bool& present) noexcept
{
    present = false;
    if (entry == nullptr)
        return true;
    if (!read_u8(view, entry, kCatalogEntryValidOffset, valid))
        return false;
    if (!read_u32(view, entry, kCatalogEntryKeyOffset, key))
        return false;
    present = true;
    return true;
}

bool find_kit(const ModKitCatalogView& view, uint32_t kit_hash, const void*& kit) noexcept
{
    kit = nullptr;
    if (view.catalog == nullptr || kit_hash == 0u)
        return false;

    uint32_t count = 0;
    if (!read_u32(view, view.catalog, kCatalogCountOffset, count))
        return false;
    if (count == 0u || count > kModKitMaxCatalogEntries)
        return false;

    const void* offsets_ptr = nullptr;
    if (!read_ptr(view, view.catalog, kCatalogOffsetsOffset, offsets_ptr))
        return false;
    if (offsets_ptr == nullptr)
        return false;

    uint8_t sorted = 0;
    uint8_t dirty = 0;
    if (!read_u8(view, view.catalog, kCatalogSortedOffset, sorted) ||
        !read_u8(view, view.catalog, kCatalogDirtyOffset, dirty))
        return false;

    const bool binary = sorted == 1u && dirty != 1u;
    auto key_at = [&](uint32_t index, uint32_t& key, uint8_t& valid, bool& present) -> bool {
        const void* delta_addr = static_cast<const uint8_t*>(offsets_ptr) +
                                 static_cast<std::size_t>(index) * sizeof(uint32_t);
        uint32_t delta = 0;
        if (!read_raw(view, delta_addr, &delta, sizeof(delta)))
            return false;
        const void* entry = nullptr;
        if (!entry_address(view.database_base, delta, entry))
            return false;
        return read_entry_key(view, entry, key, valid, present);
    };

    auto accept = [&](const uint32_t index) -> bool {
        uint32_t key = 0;
        uint8_t valid = 0;
        bool present = false;
        if (!key_at(index, key, valid, present) || !present)
            return false;
        if (key != kit_hash || valid != 1u)
            return false;
        uint32_t delta = 0;
        const void* delta_addr = static_cast<const uint8_t*>(offsets_ptr) +
                                 static_cast<std::size_t>(index) * sizeof(uint32_t);
        if (!read_raw(view, delta_addr, &delta, sizeof(delta)))
            return false;
        return entry_address(view.database_base, delta, kit) && kit != nullptr;
    };

    if (binary) {
        uint32_t lo = 0;
        uint32_t hi = count;
        while (lo < hi) {
            const uint32_t mid = lo + ((hi - lo) >> 1);
            uint32_t key = 0;
            uint8_t valid = 0;
            bool present = false;
            if (!key_at(mid, key, valid, present))
                return false;
            if (!present)
                break;
            if (key == kit_hash) {
                if (valid != 1u)
                    return true;
                return accept(mid);
            }
            if (key < kit_hash)
                lo = mid + 1u;
            else
                hi = mid;
        }
    }

    for (uint32_t index = 0; index < count; ++index) {
        uint32_t key = 0;
        uint8_t valid = 0;
        bool present = false;
        if (!key_at(index, key, valid, present))
            return false;
        if (present && key == kit_hash) {
            if (valid != 1u)
                return true;
            return accept(index);
        }
    }
    return true;
}

bool read_slots(const ModKitCatalogView& view, const void* group, ModKitGroupRecord& record) noexcept
{
    const void* holder = nullptr;
    if (!read_ptr(view, group, kModGroupSlotHolderOffset, holder))
        return false;
    if (holder == nullptr)
        return true;

    uint32_t count = 0;
    if (!read_u32(view, holder, kSlotHolderCountOffset, count))
        return false;
    if (count > kModKitMaxSlotsPerGroup)
        return false;
    if (count == 0u)
        return true;

    const void* hashes = nullptr;
    if (!read_ptr(view, holder, kSlotHolderHashesOffset, hashes))
        return false;
    if (hashes == nullptr)
        return false;

    record.slot_hashes.resize(count);
    return read_raw(view, hashes, record.slot_hashes.data(),
                    static_cast<std::size_t>(count) * sizeof(uint32_t));
}

bool read_items(const ModKitCatalogView& view, const void* group, ModKitGroupRecord& record) noexcept
{
    uint32_t count = 0;
    if (!read_u32(view, group, kModGroupItemCountOffset, count))
        return false;
    record.item_count = count;
    if (count > kModKitMaxItemsPerGroup)
        return false;
    if (count == 0u)
        return true;

    const void* items = nullptr;
    if (!read_ptr(view, group, kModGroupItemsOffset, items))
        return false;
    if (items == nullptr)
        return false;

    record.item_hashes.reserve(count);
    record.category_hashes.reserve(count);
    for (uint32_t index = 0; index < count; ++index) {
        const void* slot_addr = static_cast<const uint8_t*>(items) +
                                static_cast<std::size_t>(index) * sizeof(std::uintptr_t);
        std::uint64_t bits = 0;
        if (!read_raw(view, slot_addr, &bits, sizeof(bits)))
            return false;
        const void* item = reinterpret_cast<const void*>(static_cast<std::uintptr_t>(bits));
        if (item == nullptr)
            continue;

        uint8_t valid = 0;
        if (!read_u8(view, item, kModItemValidOffset, valid))
            return false;
        if (valid != 1u)
            continue;

        uint32_t item_hash = 0;
        if (!read_u32(view, item, kModItemHashOffset, item_hash))
            return false;

        uint32_t category = 0;
        const void* meta = nullptr;
        if (!read_ptr(view, item, kModItemMetaOffset, meta))
            return false;
        if (meta != nullptr) {
            if (!read_u32(view, meta, kModItemMetaCategoryOffset, category))
                return false;
        }

        record.item_hashes.push_back(item_hash);
        record.category_hashes.push_back(category);
    }
    return true;
}

} // namespace

bool bind_mod_kit_catalog(const void* image_base,
                          uint32_t image_size,
                          uint32_t coff_timestamp,
                          ModKitReadableFn readable,
                          void* readable_user,
                          ModKitCatalogView& view) noexcept
{
    view = {};
    if (image_base == nullptr || image_size < kGameImageSize_1_0_2_1 ||
        coff_timestamp != kGameCoffTimestamp_1_0_2_1)
        return false;

    ModKitCatalogView probe;
    probe.readable = readable;
    probe.readable_user = readable_user;

    const void* db_slot = static_cast<const uint8_t*>(image_base) + kItemDatabaseBaseRva;
    const void* cat_slot = static_cast<const uint8_t*>(image_base) + kModKitCatalogRva;
    std::uint64_t database = 0;
    std::uint64_t catalog = 0;
    if (!read_raw(probe, db_slot, &database, sizeof(database)) ||
        !read_raw(probe, cat_slot, &catalog, sizeof(catalog)))
        return false;
    if (database < kMinPointer || catalog < kMinPointer)
        return false;

    view.catalog = reinterpret_cast<const void*>(static_cast<std::uintptr_t>(catalog));
    view.database_base = static_cast<std::uintptr_t>(database);
    view.readable = readable;
    view.readable_user = readable_user;
    return true;
}

bool read_fitted_mod_kit_hash(const void* mod_component,
                              ModKitReadableFn readable,
                              void* readable_user,
                              uint32_t& kit_hash) noexcept
{
    kit_hash = 0;
    ModKitCatalogView view;
    view.readable = readable;
    view.readable_user = readable_user;
    return read_u32(view, mod_component, kFittedModKitHashOffset, kit_hash);
}

bool observe_mod_kit(const ModKitCatalogView& view, uint32_t kit_hash, ModKitObservation& out) noexcept
{
    out = {};
    out.kit_hash = kit_hash;
    const void* kit = nullptr;
    if (!find_kit(view, kit_hash, kit))
        return false;
    if (kit == nullptr)
        return true;

    uint8_t kit_valid = 0;
    uint32_t stored_hash = 0;
    if (!read_u8(view, kit, kCatalogEntryValidOffset, kit_valid) ||
        !read_u32(view, kit, kCatalogEntryKeyOffset, stored_hash))
        return false;
    if (kit_valid != 1u || stored_hash != kit_hash)
        return false;

    uint32_t group_count = 0;
    if (!read_u32(view, kit, kModKitGroupCountOffset, group_count))
        return false;
    if (group_count > kModKitMaxGroups)
        return false;

    const void* groups = nullptr;
    if (group_count != 0u) {
        if (!read_ptr(view, kit, kModKitGroupsOffset, groups) || groups == nullptr)
            return false;
    }

    out.groups.reserve(group_count);
    for (uint32_t index = 0; index < group_count; ++index) {
        const void* slot = static_cast<const uint8_t*>(groups) +
                           static_cast<std::size_t>(index) * sizeof(std::uintptr_t);
        std::uint64_t bits = 0;
        if (!read_raw(view, slot, &bits, sizeof(bits)))
            return false;
        const void* group = reinterpret_cast<const void*>(static_cast<std::uintptr_t>(bits));
        if (group == nullptr)
            continue;

        ModKitGroupRecord record;
        record.group_index = index;
        if (!read_slots(view, group, record) || !read_items(view, group, record))
            return false;
        out.groups.push_back(std::move(record));
    }
    return true;
}

void ModKitObservationRing::clear() noexcept
{
    for (auto& slot : slots_)
        slot = {};
    head_ = 0;
    count_ = 0;
    sequence_ = 0;
}

bool ModKitObservationRing::push(ModKitObservation record) noexcept
{
    try {
        Slot slot;
        slot.sequence = ++sequence_;
        slot.record = std::move(record);
        slots_[head_] = std::move(slot);
    } catch (...) {
        return false;
    }
    head_ = (head_ + 1u) % kModKitObserveRingDepth;
    if (count_ < kModKitObserveRingDepth)
        ++count_;
    return true;
}

std::size_t ModKitObservationRing::size() const noexcept
{
    return count_;
}

uint64_t ModKitObservationRing::latest_sequence() const noexcept
{
    return sequence_;
}

bool ModKitObservationRing::at(std::size_t index, ModKitObservation& out, uint64_t& sequence) const
{
    if (index >= count_)
        return false;
    const std::size_t oldest = (count_ == kModKitObserveRingDepth) ? head_ : 0u;
    const std::size_t pos = (oldest + index) % kModKitObserveRingDepth;
    out = slots_[pos].record;
    sequence = slots_[pos].sequence;
    return true;
}

} // namespace vise::core
