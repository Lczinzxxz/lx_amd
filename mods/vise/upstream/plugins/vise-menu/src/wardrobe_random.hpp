#pragma once

// Random outfit planner for the Wardrobe page ("Randomize Outfit" / "Randomize Slot").
// Idea credit (MIT): Menyoo DX12 v3.1.8 "Randomize Outfit (Full Reroll)".
//
// Pure and portable: the caller passes the catalog, a seeded RNG, the lock mask, the
// gender filter and a worn-item predicate, and gets back at most one item per slot.

#include "wardrobe_logic.hpp"

#include <array>
#include <cstddef>
#include <cstdint>
#include <optional>
#include <vector>

namespace vise_menu::wardrobe_random {

struct RandomSlotInfo {
    const char* name;
    std::array<uint16_t, 4> cats;
    uint8_t cat_count;
};

// Wardrobe catalog category indices per slot. The slots never overlap on body places
// (see wardrobe_logic::wardrobe_categories_conflict), so one pick per slot is one item
// per exclusive slot. Full-body outfits are left out: they would replace Top and Legs.
inline constexpr std::array<RandomSlotInfo, 7> kRandomSlots = {{
    {"Hair",    {31u, 0u, 0u, 0u},    1u},
    {"Hat",     {17u, 0u, 0u, 0u},    1u},
    {"Glasses", {20u, 0u, 0u, 0u},    1u},
    {"Top",     {0u, 1u, 2u, 3u},     4u},
    {"Jacket",  {4u, 0u, 0u, 0u},     1u},
    {"Legs",    {10u, 11u, 12u, 14u}, 4u},
    {"Shoes",   {15u, 0u, 0u, 0u},    1u},
}};

inline constexpr std::size_t kRandomSlotCount = kRandomSlots.size();
inline constexpr uint32_t kAllRandomSlotsMask = (1u << kRandomSlotCount) - 1u;

[[nodiscard]] inline constexpr uint32_t random_slot_bit(std::size_t slot) noexcept {
    return (slot < kRandomSlotCount) ? (1u << slot) : 0u;
}

[[nodiscard]] inline constexpr bool random_slot_has_category(std::size_t slot, uint16_t cat) noexcept {
    if (slot >= kRandomSlotCount) {
        return false;
    }
    const RandomSlotInfo& info = kRandomSlots[slot];
    for (std::size_t i = 0u; i < info.cat_count; ++i) {
        if (info.cats[i] == cat) {
            return true;
        }
    }
    return false;
}

[[nodiscard]] inline constexpr std::optional<std::size_t> random_slot_for_category(uint16_t cat) noexcept {
    for (std::size_t s = 0u; s < kRandomSlotCount; ++s) {
        if (random_slot_has_category(s, cat)) {
            return s;
        }
    }
    return std::nullopt;
}

// SplitMix64: small, seedable and identical on every platform (std distributions are not).
struct WardrobeRng {
    uint64_t state = 0u;

    constexpr WardrobeRng() noexcept = default;
    explicit constexpr WardrobeRng(uint64_t seed) noexcept : state(seed) {}

    constexpr uint64_t next() noexcept {
        state += 0x9E3779B97F4A7C15ull;
        uint64_t z = state;
        z = (z ^ (z >> 30u)) * 0xBF58476D1CE4E5B9ull;
        z = (z ^ (z >> 27u)) * 0x94D049BB133111EBull;
        return z ^ (z >> 31u);
    }

    // Uniform-enough index in [0, n); 0 when n == 0.
    constexpr uint32_t below(uint32_t n) noexcept {
        if (n == 0u) {
            return 0u;
        }
        return static_cast<uint32_t>(((next() >> 32u) * static_cast<uint64_t>(n)) >> 32u);
    }
};

struct RandomOutfitPick {
    std::size_t slot = 0u;
    uint32_t item_hash = 0u;
    std::size_t item_index = 0u;
};

// Last random pick per slot (0 = none yet); the planner never repeats it.
using RandomLastPicks = std::array<uint32_t, kRandomSlotCount>;

// Plans one random item per slot in `slot_mask` that is not in `lock_mask`.
// `items` exposes `.item_hash` and `.category_idx`; `eligible(item)` applies the gender /
// "Show All Genders" filter; `is_worn(hash)` reports items already on the ped.
// Never picks a worn item, the slot's previous random pick, a base body item, or an item
// whose category conflicts with an earlier pick. A slot with no candidate is skipped.
// `last_picks` is updated with the new picks.
template <typename ItemRange, typename Eligible, typename IsWorn>
[[nodiscard]] inline std::vector<RandomOutfitPick> plan_random_outfit(
    const ItemRange& items,
    uint32_t slot_mask,
    uint32_t lock_mask,
    RandomLastPicks& last_picks,
    WardrobeRng& rng,
    Eligible&& eligible,
    IsWorn&& is_worn) {
    std::vector<RandomOutfitPick> picks;
    std::vector<uint16_t> picked_cats;
    const uint32_t roll_mask = slot_mask & ~lock_mask & kAllRandomSlotsMask;

    for (std::size_t slot = 0u; slot < kRandomSlotCount; ++slot) {
        if ((roll_mask & random_slot_bit(slot)) == 0u) {
            continue;
        }
        auto is_candidate = [&](const auto& item) -> bool {
            const uint32_t h = item.item_hash;
            if (h == 0u || wardrobe_logic::is_wardrobe_body_item(h) || h == last_picks[slot]) {
                return false;
            }
            if (!random_slot_has_category(slot, item.category_idx)) {
                return false;
            }
            for (const uint16_t pc : picked_cats) {
                if (wardrobe_logic::wardrobe_categories_conflict(pc, item.category_idx)) {
                    return false;
                }
            }
            return eligible(item) && !is_worn(h);
        };

        uint32_t count = 0u;
        for (const auto& item : items) {
            if (is_candidate(item)) {
                ++count;
            }
        }
        if (count == 0u) {
            continue;
        }
        uint32_t want = rng.below(count);
        std::size_t idx = 0u;
        for (const auto& item : items) {
            if (is_candidate(item)) {
                if (want == 0u) {
                    picks.push_back({slot, item.item_hash, idx});
                    picked_cats.push_back(item.category_idx);
                    last_picks[slot] = item.item_hash;
                    break;
                }
                --want;
            }
            ++idx;
        }
    }
    return picks;
}

} // namespace vise_menu::wardrobe_random
