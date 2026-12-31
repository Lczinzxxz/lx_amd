#pragma once

// Read-only VI 1.0.2.1 weapon and ammo catalogs.
// Entry addresses are `db_base + u32_offset`. Clip size and reload clipset are
// not on this path; this walker only reads.

#include <cstddef>
#include <cstdint>
#include <string_view>
#include <vector>

namespace vise::luau::weapon {

// Same reader for a live process (`guarded_read`) and an offline synthetic map.
using ReadMemFn = bool (*)(void* ctx, std::uintptr_t addr, void* out, std::size_t size) noexcept;

inline constexpr std::uintptr_t kItemDatabaseBaseRva = 0x0AB83EC0u;
inline constexpr std::uintptr_t kWeaponCatalogRva = 0x0A922FC0u;
inline constexpr std::uintptr_t kAmmoCatalogRva = 0x0A922F80u;
inline constexpr std::uintptr_t kWeaponCatalogVtableRva = 0x063EA430u;
inline constexpr std::uintptr_t kAmmoCatalogVtableRva = 0x063E9010u;
inline constexpr std::uint32_t kWeaponCatalogTypeTag = 0xE3F5F1A0u;
inline constexpr std::uint32_t kAmmoCatalogTypeTag = 0xA7900485u;
inline constexpr std::uint32_t kMaxWeaponCatalogCapacity = 4096u;
inline constexpr std::uint32_t kMaxAmmoCatalogCapacity = 512u;
inline constexpr std::uint32_t kMaxAmmoSlotsPerWeapon = 16u;

// Case-insensitive ASCII Jenkins one-at-a-time, the vise.joaat mix.
[[nodiscard]] constexpr std::uint32_t joaat32(std::string_view text) noexcept
{
    std::uint32_t hash = 0u;
    for (std::size_t i = 0u; i < text.size(); ++i) {
        unsigned char byte = static_cast<unsigned char>(text[i]);
        if (byte >= static_cast<unsigned char>('A') && byte <= static_cast<unsigned char>('Z'))
            byte = static_cast<unsigned char>(byte - static_cast<unsigned char>('A') +
                                               static_cast<unsigned char>('a'));
        hash += static_cast<std::uint32_t>(byte);
        hash += (hash << 10u);
        hash ^= (hash >> 6u);
    }
    hash += (hash << 3u);
    hash ^= (hash >> 11u);
    hash += (hash << 15u);
    return hash;
}

static_assert(joaat32("GROUP_PISTOL") == 0x18D5FA97u);
static_assert(joaat32("GROUP_REVOLVER") == 0xBE5B8969u);
static_assert(joaat32("GROUP_SMG") == 0xC6E9A5C5u);
static_assert(joaat32("GROUP_SHOTGUN") == 0x33431399u);
static_assert(joaat32("GROUP_RIFLE") == 0x39D5C192u);
static_assert(joaat32("GROUP_SNIPER") == 0xB7BBD827u);
static_assert(joaat32("GROUP_HEAVY") == 0xA27A4F9Fu);
static_assert(joaat32("GROUP_LAUNCHER") == 0x992827F7u);
static_assert(joaat32("GROUP_THROWN") == 0x5C4C5883u);
static_assert(joaat32("GROUP_MELEE") == 0xD49321D4u);

struct WeaponAmmoSlotInfo {
    std::uint32_t slot_hash = 0u;
    std::uint32_t ammo_hash = 0u; // 0 when the slot has no ammo entry
};

struct WeaponCatalogEntry {
    std::uint32_t hash = 0u;
    std::uint32_t group_hash = 0u;
    const char* group_name = nullptr; // null when the hash is not a known GROUP_* name
    std::uint32_t default_ammo_hash = 0u;
    std::vector<WeaponAmmoSlotInfo> ammo_slots;
};

struct AmmoCatalogEntry {
    std::uint32_t hash = 0u;
    std::uint8_t inner_kind = 0u;
    bool has_inner_kind = false;
};

struct WeaponCatalogSnapshot {
    bool available = false;
    std::uint32_t capacity = 0u;
    std::uint32_t count = 0u;
    bool sorted = false;
    bool dirty = false;
    std::uint32_t ammo_capacity = 0u;
    std::uint32_t ammo_count = 0u;
    std::vector<WeaponCatalogEntry> weapons;
    std::vector<AmmoCatalogEntry> ammo;
};

// Known GROUP_* names from the 1.0.2.1 stat blob. Unknown hashes return null.
[[nodiscard]] const char* group_name(std::uint32_t group_hash) noexcept;

// `available` is false when the image is missing, the headers disagree with the
// 1.0.2.1 tags, a count exceeds its capacity, or a required pointer cannot be read.
[[nodiscard]] WeaponCatalogSnapshot walk_weapon_catalog(std::uintptr_t image_base,
                                                        ReadMemFn read,
                                                        void* ctx);

// Offline hook. A null `read` or a zero `image_base` clears it. While set,
// current_weapon_catalog walks this image instead of the host game image.
// The hook belongs to this module (the plugin and a test executable do not share it).
void set_weapon_catalog_override(std::uintptr_t image_base, ReadMemFn read, void* ctx) noexcept;

[[nodiscard]] WeaponCatalogSnapshot current_weapon_catalog(std::uintptr_t live_image_base);

inline const WeaponCatalogEntry* find_weapon(const WeaponCatalogSnapshot& snapshot,
                                             std::uint32_t hash) noexcept
{
    if (!snapshot.available)
        return nullptr;
    for (const auto& entry : snapshot.weapons) {
        if (entry.hash == hash)
            return &entry;
    }
    return nullptr;
}

} // namespace vise::luau::weapon
