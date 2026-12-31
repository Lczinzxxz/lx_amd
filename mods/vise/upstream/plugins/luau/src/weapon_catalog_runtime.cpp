#include "weapon_catalog_runtime.hpp"

#include "guarded_read.hpp"

#include <atomic>
#include <cstdint>
#include <new>
#include <utility>

namespace vise::luau::weapon {
namespace {

static_assert(sizeof(std::uintptr_t) == 8u, "1.0.2.1 weapon catalog is a 64-bit image");

// Same user-space window as guarded_read. Addresses outside it are not pointers.
constexpr std::uint64_t kLowestUserAddress = 0x10000ull;
#if defined(_WIN32)
constexpr std::uint64_t kHighestUserAddress = 0x00007FFFFFFEFFFFull;
#else
constexpr std::uint64_t kHighestUserAddress = 0x00FFFFFFFFFFFFFFull;
#endif

constexpr std::uint64_t kWeaponInfoSpec = 0x10u;
constexpr std::uint64_t kWeaponInfoSlots = 0x110u;
constexpr std::uint64_t kWeaponInfoSlotCount = 0x118u;
constexpr std::uint64_t kSlotHash = 0x20u;
constexpr std::uint64_t kSlotAmmo = 0x28u;
constexpr std::uint64_t kEntryKey = 0x20u;
constexpr std::uint64_t kWeaponInfo = 0x28u;
constexpr std::uint64_t kAmmoInner = 0x10u;
constexpr std::uint64_t kSpecGroup = 0x2Cu;
constexpr std::uint64_t kInnerKind = 0x20u;

struct OverrideState {
    std::atomic<ReadMemFn> read{nullptr};
    std::atomic<void*> ctx{nullptr};
    std::atomic<std::uintptr_t> image_base{0};
};

OverrideState g_override{};

struct CatalogHeader {
    std::uint32_t capacity = 0u;
    std::uint32_t count = 0u;
    std::uint64_t offsets = 0u;
    bool sorted = false;
    bool dirty = false;
};

[[nodiscard]] bool add_addr(std::uint64_t base, std::uint64_t delta, std::uint64_t& out) noexcept
{
    if (delta > kHighestUserAddress - base)
        return false;
    out = base + delta;
    return true;
}

[[nodiscard]] bool range_ok(std::uint64_t addr, std::uint64_t size) noexcept
{
    if (size == 0u || addr < kLowestUserAddress || addr > kHighestUserAddress)
        return false;
    if (size - 1u > kHighestUserAddress - addr)
        return false;
    return true;
}

[[nodiscard]] bool canonical_object(std::uint64_t addr) noexcept
{
    return range_ok(addr, 8u) && (addr & 7u) == 0u;
}

[[nodiscard]] bool read_raw(ReadMemFn read, void* ctx, std::uint64_t addr, void* out,
                            std::size_t size) noexcept
{
    if (read == nullptr || out == nullptr || !range_ok(addr, size))
        return false;
    return read(ctx, static_cast<std::uintptr_t>(addr), out, size);
}

[[nodiscard]] bool read_u64(ReadMemFn read, void* ctx, std::uint64_t addr, std::uint64_t& out) noexcept
{
    return read_raw(read, ctx, addr, &out, sizeof(out));
}

[[nodiscard]] bool read_u32(ReadMemFn read, void* ctx, std::uint64_t addr, std::uint32_t& out) noexcept
{
    return read_raw(read, ctx, addr, &out, sizeof(out));
}

[[nodiscard]] bool read_u16(ReadMemFn read, void* ctx, std::uint64_t addr, std::uint16_t& out) noexcept
{
    return read_raw(read, ctx, addr, &out, sizeof(out));
}

[[nodiscard]] bool read_u8(ReadMemFn read, void* ctx, std::uint64_t addr, std::uint8_t& out) noexcept
{
    return read_raw(read, ctx, addr, &out, sizeof(out));
}

[[nodiscard]] bool read_header(ReadMemFn read, void* ctx, std::uint64_t header, std::uintptr_t image_base,
                               std::uintptr_t vtable_rva, std::uint32_t type_tag, std::uint32_t max_capacity,
                               bool read_flags, CatalogHeader& out) noexcept
{
    const std::uint64_t header_bytes = read_flags ? 0x22u : 0x20u;
    if (!canonical_object(header) || !range_ok(header, header_bytes))
        return false;

    std::uint64_t expect_vtable = 0u;
    if (!add_addr(static_cast<std::uint64_t>(image_base), static_cast<std::uint64_t>(vtable_rva),
                  expect_vtable) ||
        !range_ok(expect_vtable, 8u))
        return false;

    std::uint64_t vtable = 0u;
    std::uint32_t tag = 0u;
    std::uint32_t capacity = 0u;
    std::uint32_t count = 0u;
    std::uint64_t offsets = 0u;
    if (!read_u64(read, ctx, header, vtable) || vtable != expect_vtable)
        return false;
    if (!read_u32(read, ctx, header + 0x08u, tag) || tag != type_tag)
        return false;
    if (!read_u32(read, ctx, header + 0x10u, capacity) || !read_u32(read, ctx, header + 0x14u, count))
        return false;
    if (capacity > max_capacity || count > capacity)
        return false;
    if (!read_u64(read, ctx, header + 0x18u, offsets))
        return false;
    if (count > 0u) {
        if ((offsets & 3u) != 0u)
            return false;
        const std::uint64_t bytes = static_cast<std::uint64_t>(count) * 4u;
        if (!range_ok(offsets, bytes))
            return false;
    }

    bool sorted = false;
    bool dirty = false;
    if (read_flags) {
        std::uint8_t sorted_byte = 0u;
        std::uint8_t dirty_byte = 0u;
        if (!read_u8(read, ctx, header + 0x20u, sorted_byte) ||
            !read_u8(read, ctx, header + 0x21u, dirty_byte))
            return false;
        sorted = sorted_byte != 0u;
        dirty = dirty_byte != 0u;
    }

    out.capacity = capacity;
    out.count = count;
    out.offsets = offsets;
    out.sorted = sorted;
    out.dirty = dirty;
    return true;
}

[[nodiscard]] bool read_offset(ReadMemFn read, void* ctx, std::uint64_t db, std::uint64_t offsets,
                               std::uint32_t index, std::uint64_t& entry) noexcept
{
    const std::uint64_t slot = static_cast<std::uint64_t>(index) * 4u;
    std::uint64_t addr = 0u;
    std::uint32_t offset = 0u;
    if (!add_addr(offsets, slot, addr) || !read_u32(read, ctx, addr, offset))
        return false;
    if (!add_addr(db, offset, entry) || !canonical_object(entry))
        return false;
    return true;
}

[[nodiscard]] bool read_weapon(ReadMemFn read, void* ctx, std::uint64_t entry,
                               WeaponCatalogEntry& out)
{
    std::uint32_t key = 0u;
    std::uint64_t info = 0u;
    if (!read_u32(read, ctx, entry + kEntryKey, key) || !read_u64(read, ctx, entry + kWeaponInfo, info) ||
        !canonical_object(info))
        return false;

    std::uint64_t spec = 0u;
    std::uint64_t slots = 0u;
    std::uint16_t slot_count = 0u;
    if (!read_u64(read, ctx, info + kWeaponInfoSpec, spec) || !canonical_object(spec))
        return false;
    if (!read_u64(read, ctx, info + kWeaponInfoSlots, slots) ||
        !read_u16(read, ctx, info + kWeaponInfoSlotCount, slot_count))
        return false;

    std::uint32_t group_hash = 0u;
    if (!read_u32(read, ctx, spec + kSpecGroup, group_hash))
        return false;

    std::uint32_t capped = slot_count;
    if (capped > kMaxAmmoSlotsPerWeapon)
        capped = kMaxAmmoSlotsPerWeapon;
    if (capped > 0u) {
        const std::uint64_t bytes = static_cast<std::uint64_t>(capped) * 8u;
        if (!canonical_object(slots) || !range_ok(slots, bytes))
            return false;
    }

    std::vector<WeaponAmmoSlotInfo> ammo_slots;
    ammo_slots.reserve(capped);
    for (std::uint32_t i = 0u; i < capped; ++i) {
        const std::uint64_t slot_addr_off = static_cast<std::uint64_t>(i) * 8u;
        std::uint64_t slot_ptr_addr = 0u;
        std::uint64_t slot = 0u;
        if (!add_addr(slots, slot_addr_off, slot_ptr_addr) || !read_u64(read, ctx, slot_ptr_addr, slot) ||
            !canonical_object(slot))
            return false;
        WeaponAmmoSlotInfo slot_info;
        if (!read_u32(read, ctx, slot + kSlotHash, slot_info.slot_hash))
            return false;
        std::uint64_t ammo = 0u;
        if (!read_u64(read, ctx, slot + kSlotAmmo, ammo))
            return false;
        if (ammo != 0u) {
            if (!canonical_object(ammo) || !read_u32(read, ctx, ammo + kEntryKey, slot_info.ammo_hash))
                return false;
        }
        ammo_slots.push_back(slot_info);
    }

    out.hash = key;
    out.group_hash = group_hash;
    out.group_name = group_name(group_hash);
    out.default_ammo_hash = ammo_slots.empty() ? 0u : ammo_slots[0].ammo_hash;
    out.ammo_slots = std::move(ammo_slots);
    return true;
}

[[nodiscard]] bool read_ammo(ReadMemFn read, void* ctx, std::uint64_t entry, AmmoCatalogEntry& out) noexcept
{
    std::uint32_t key = 0u;
    std::uint64_t inner = 0u;
    if (!read_u32(read, ctx, entry + kEntryKey, key) || !read_u64(read, ctx, entry + kAmmoInner, inner))
        return false;

    out.hash = key;
    out.inner_kind = 0u;
    out.has_inner_kind = false;
    if (inner != 0u && canonical_object(inner)) {
        std::uint8_t kind = 0u;
        if (read_u8(read, ctx, inner + kInnerKind, kind)) {
            out.inner_kind = kind;
            out.has_inner_kind = true;
        }
    }
    return true;
}

[[nodiscard]] bool build_snapshot(std::uintptr_t image_base, ReadMemFn read, void* ctx,
                                  WeaponCatalogSnapshot& out)
{
    if (image_base == 0u || read == nullptr)
        return false;

    std::uint64_t db_addr = 0u;
    std::uint64_t weapon_addr = 0u;
    std::uint64_t ammo_addr = 0u;
    const auto base = static_cast<std::uint64_t>(image_base);
    if (!add_addr(base, static_cast<std::uint64_t>(kItemDatabaseBaseRva), db_addr) ||
        !add_addr(base, static_cast<std::uint64_t>(kWeaponCatalogRva), weapon_addr) ||
        !add_addr(base, static_cast<std::uint64_t>(kAmmoCatalogRva), ammo_addr))
        return false;

    std::uint64_t db = 0u;
    std::uint64_t weapon = 0u;
    std::uint64_t ammo = 0u;
    if (!read_u64(read, ctx, db_addr, db) || !canonical_object(db))
        return false;
    if (!read_u64(read, ctx, weapon_addr, weapon) || !canonical_object(weapon))
        return false;
    if (!read_u64(read, ctx, ammo_addr, ammo) || !canonical_object(ammo))
        return false;

    CatalogHeader weapon_header;
    CatalogHeader ammo_header;
    if (!read_header(read, ctx, weapon, image_base, kWeaponCatalogVtableRva, kWeaponCatalogTypeTag,
                     kMaxWeaponCatalogCapacity, true, weapon_header))
        return false;
    if (!read_header(read, ctx, ammo, image_base, kAmmoCatalogVtableRva, kAmmoCatalogTypeTag,
                     kMaxAmmoCatalogCapacity, false, ammo_header))
        return false;

    std::vector<WeaponCatalogEntry> weapons;
    weapons.reserve(weapon_header.count);
    for (std::uint32_t i = 0u; i < weapon_header.count; ++i) {
        std::uint64_t entry = 0u;
        WeaponCatalogEntry row;
        if (!read_offset(read, ctx, db, weapon_header.offsets, i, entry) || !read_weapon(read, ctx, entry, row))
            return false;
        weapons.push_back(std::move(row));
    }

    std::vector<AmmoCatalogEntry> ammo_rows;
    ammo_rows.reserve(ammo_header.count);
    for (std::uint32_t i = 0u; i < ammo_header.count; ++i) {
        std::uint64_t entry = 0u;
        AmmoCatalogEntry row;
        if (!read_offset(read, ctx, db, ammo_header.offsets, i, entry) || !read_ammo(read, ctx, entry, row))
            return false;
        ammo_rows.push_back(row);
    }

    WeaponCatalogSnapshot built;
    built.available = true;
    built.capacity = weapon_header.capacity;
    built.count = weapon_header.count;
    built.sorted = weapon_header.sorted;
    built.dirty = weapon_header.dirty;
    built.ammo_capacity = ammo_header.capacity;
    built.ammo_count = ammo_header.count;
    built.weapons = std::move(weapons);
    built.ammo = std::move(ammo_rows);
    out = std::move(built);
    return true;
}

bool guarded_read_adapter(void*, std::uintptr_t addr, void* out, std::size_t size) noexcept
{
    return vise::luau::read_bytes(static_cast<std::uint64_t>(addr), out, size);
}

} // namespace

const char* group_name(std::uint32_t group_hash) noexcept
{
    struct Row {
        std::uint32_t hash;
        const char* name;
    };
    static constexpr Row kRows[] = {
        {0x18D5FA97u, "GROUP_PISTOL"},   {0xBE5B8969u, "GROUP_REVOLVER"},
        {0xC6E9A5C5u, "GROUP_SMG"},      {0x33431399u, "GROUP_SHOTGUN"},
        {0x39D5C192u, "GROUP_RIFLE"},    {0xB7BBD827u, "GROUP_SNIPER"},
        {0xA27A4F9Fu, "GROUP_HEAVY"},    {0x992827F7u, "GROUP_LAUNCHER"},
        {0x5C4C5883u, "GROUP_THROWN"},   {0xD49321D4u, "GROUP_MELEE"},
    };
    for (const auto& row : kRows) {
        if (row.hash == group_hash)
            return row.name;
    }
    return nullptr;
}

WeaponCatalogSnapshot walk_weapon_catalog(std::uintptr_t image_base, ReadMemFn read, void* ctx)
{
    try {
        WeaponCatalogSnapshot out;
        if (!build_snapshot(image_base, read, ctx, out))
            return {};
        return out;
    } catch (const std::bad_alloc&) {
        return {};
    }
}

void set_weapon_catalog_override(std::uintptr_t image_base, ReadMemFn read, void* ctx) noexcept
{
    if (read == nullptr || image_base == 0u) {
        g_override.read.store(nullptr, std::memory_order_release);
        g_override.ctx.store(nullptr, std::memory_order_release);
        g_override.image_base.store(0u, std::memory_order_release);
        return;
    }
    g_override.image_base.store(image_base, std::memory_order_relaxed);
    g_override.ctx.store(ctx, std::memory_order_relaxed);
    g_override.read.store(read, std::memory_order_release);
}

WeaponCatalogSnapshot current_weapon_catalog(std::uintptr_t live_image_base)
{
    const ReadMemFn hooked = g_override.read.load(std::memory_order_acquire);
    if (hooked != nullptr) {
        const std::uintptr_t base = g_override.image_base.load(std::memory_order_relaxed);
        void* ctx = g_override.ctx.load(std::memory_order_relaxed);
        return walk_weapon_catalog(base, hooked, ctx);
    }
    if (live_image_base == 0u)
        return {};
    return walk_weapon_catalog(live_image_base, guarded_read_adapter, nullptr);
}

} // namespace vise::luau::weapon
