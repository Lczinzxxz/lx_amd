#pragma once

#include "natives.hpp"
#include "ped_catalog_data.hpp"

#include <vise.hpp>

#include <algorithm>
#include <array>
#include <cctype>
#include <charconv>
#include <cmath>
#include <cstdint>
#include <cstdio>
#include <string>
#include <string_view>
#include <vector>

namespace vise_menu {

inline constexpr std::size_t kMaxSpawnedObjects = 64u;
inline constexpr uint32_t kInvalidOutfitCollection = 0xFFFFFFFFu;

struct VerifiedPropEntry {
    uint64_t hash64;
    const char* internal_name;
    const char* display_name;
    const char* category;
    const char* description;
};

// Binary-verified VI 1.0.2.1 non-giant prop/object archetypes.
// Primary Object Spawner workflow uses scarlett::enumerate_human_scale_props() from g_ObjectPool + CModelInfo
// (rejecting all >14m giant building/construction shells).
inline constexpr std::array<VerifiedPropEntry, 2> kVerifiedPropCatalog = {{
    {0x2C99CD370F6D3C78ULL, "Prop_Am_CS_Construction_Lift_01a_Anim", "Construction Lift",
     "Construction", "Binary-verified 1.0.2.1 ElevatorManager construction lift prop (.rdata:0x0677FB3B)."},
    {0x0C686280B006F6B0ULL, "0x0C686280B006F6B0", "World Prop (0x0C686280B006F6B0)",
     "World", "Binary-verified 1.0.2.1 CModelInfo archetype referenced at 0x02E7BF40."},
}};

struct VerifiedPedEntry {
    uint64_t hash64;
    const char* internal_name;
    const char* display_name;
    const char* category;
    const char* description;
};

// Binary-verified VI 1.0.2.1 ped & wildlife archetypes from game_scarlett_master.exe.
// Additional live NPCs are discovered dynamically from CModelInfo (MI_TYPE_PED == 6) and g_RawPedPool.
inline constexpr std::array<VerifiedPedEntry, 6> kVerifiedPedCatalog = {{
    {0xB7431D4F0C0A634FULL, "player_jason", "Jason (player_jason)",
     "Protagonist", "Binary-verified 1.0.2.1 Jason protagonist model (MM3-64 0xB7431D4F0C0A634F)."},
    {0xA6B910D64A400959ULL, "player_lucia", "Lucia (player_lucia)",
     "Protagonist", "Binary-verified 1.0.2.1 Lucia protagonist model (MM3-64 0xA6B910D64A400959)."},
    {0x6B13B6B43F959856ULL, "protagonist_model_a", "Protagonist Archetype A",
     "Protagonist", "Binary-verified 1.0.2.1 hardcoded protagonist ped model (predicate 0x00051B90)."},
    {0xFBF1DAE41545B75DULL, "protagonist_model_b", "Protagonist Archetype B",
     "Protagonist", "Binary-verified 1.0.2.1 hardcoded protagonist ped model (predicate 0x00051B90)."},
    {0xE16499EB1B7A6734ULL, "a_c_alligator_01", "Leonida Alligator",
     "Wildlife", "Binary-verified 1.0.2.1 wildlife ped archetype (PSO init 0x05B1D3E0)."},
    {0xD5F0871D393437EFULL, "a_c_sharktiger", "Tiger Shark",
     "Wildlife", "Binary-verified 1.0.2.1 wildlife ped archetype (PSO init 0x059C54EC)."},
}};

struct WardrobeTagEntry {
    uint32_t tag_hash;
    const char* tag_name;
    const char* display_name;
    const char* description;
};

// Slot/tag JOAAT32 hashes for story inventory wardrobe stripping + NPC outfit-collection fallback.
inline constexpr std::array<WardrobeTagEntry, 10> kWardrobeStripTags = {{
    {natives::joaat32("outfits"),     "outfits",     "Full Outfit / Jumpsuit", "Removes worn full-body outfits/jumpsuits/dresses and clears story outfit overrides."},
    {natives::joaat32("hats"),        "hats",        "Hat / Headwear",         "Removes worn hats, caps, and helmets."},
    {natives::joaat32("eyewear"),     "eyewear",     "Glasses / Eyewear",      "Removes worn glasses and eyewear."},
    {natives::joaat32("masks"),       "masks",       "Mask / Facewear",        "Removes worn masks and facewear."},
    {natives::joaat32("shirts_full"), "shirts_full", "Shirt / Top",            "Removes worn t-shirts, shirts, sweatshirts, hoodies, and tops."},
    {natives::joaat32("coats"),       "coats",       "Jacket / Coat",          "Removes worn jackets, coats, and vests."},
    {natives::joaat32("pants"),       "pants",       "Pants / Bottoms",        "Removes worn pants, shorts, skirts, and leggings."},
    {natives::joaat32("boots"),       "boots",       "Shoes / Footwear",       "Removes worn shoes and socks."},
    {natives::joaat32("accessories"), "accessories", "Bag / Accessories",      "Removes worn bags, gloves, headphones, and body armor."},
    {natives::joaat32("jewelry"),     "jewelry",     "Jewelry / Watch",        "Removes worn necklaces, watches, bracelets, and rings."},
}};

struct FacialMoodEntry {
    uint32_t mood_hash;
    const char* internal_name;
    const char* display_name;
    const char* description;
};

// Facial mood hashes for PED::_SET_PLAYER_FACIAL_MOOD (0x59791CA11BEAE9E6) and
// PED::_CLEAR_PLAYER_FACIAL_MOOD (0xCFD4D778F92C407C).
inline constexpr std::array<FacialMoodEntry, 10> kFacialMoodPresets = {{
    {0x00000000u,                        "default",         "Default (Clear)",  "Clears any active facial mood override via _CLEAR_PLAYER_FACIAL_MOOD."},
    {0x65D316E0u,                        "mood_special_a",  "Special Mood A",   "Binary-verified 1.0.2.1 special facial mood hash (0x65D316E0)."},
    {0x0B416790u,                        "mood_special_b",  "Special Mood B",   "Binary-verified 1.0.2.1 special facial mood hash (0x0B416790)."},
    {natives::joaat32("mood_normal_1"),  "mood_normal_1",   "Normal",           "Neutral facial expression (joaat32('mood_normal_1'))."},
    {natives::joaat32("mood_happy_1"),   "mood_happy_1",    "Happy",            "Smiling / upbeat expression (joaat32('mood_happy_1'))."},
    {natives::joaat32("mood_angry_1"),   "mood_angry_1",    "Angry",            "Angry scowl expression (joaat32('mood_angry_1'))."},
    {natives::joaat32("mood_aiming_1"),  "mood_aiming_1",   "Focused / Aiming", "Focused combat expression (joaat32('mood_aiming_1'))."},
    {natives::joaat32("mood_injured_1"), "mood_injured_1",  "Injured",          "Wincing / injured expression (joaat32('mood_injured_1'))."},
    {natives::joaat32("mood_stressed_1"),"mood_stressed_1", "Stressed",         "Tense / stressed expression (joaat32('mood_stressed_1'))."},
    {natives::joaat32("mood_drunk_1"),   "mood_drunk_1",    "Drunk",            "Relaxed / drunk expression (joaat32('mood_drunk_1'))."},
}};

struct ObjectSpawnOptions {
    bool place_on_ground = true;
    bool spawn_frozen = true;
    bool dynamic = false;
};

struct LiveModelEntry {
    uint64_t hash64 = 0u;
    std::string label;
    bool is_known = false;
};

struct NearbyPedEntry {
    vise::NativeHandle handle{};
    uint64_t model_hash64 = 0u;
    std::string label;
    float distance_m = 0.0f;
};

struct SpawnedObjectEntry {
    vise::NativeHandle handle{};
    uint64_t model_hash64 = 0u;
    std::string label;
    bool frozen = false;
    bool collision_enabled = true;
    bool visible = true;
    bool attached_to_player = false;
    bool dynamic = false;
    bool from_prop_set = false;
};

struct LiveOutfitPresetEntry {
    uint32_t preset_hash = 0u;
    std::string label;
};

struct LiveWardrobeItemEntry {
    uint32_t item_hash = 0u;
    uint32_t default_variant_hash = 0u;
    uint32_t slot_or_tag_hash = 0u;
    int32_t variant_count = 0;
    bool is_kit = false;
    std::string label;
};

struct WardrobeGroomingState {
    float outfit_dirt = 0.0f;
    float outfit_wetness = 0.0f;
    float hair_wetness = 0.0f;
    float ped_sweat = 0.0f;
    int facial_mood_index = 0;
    bool has_saved_snapshot = false;
    uint32_t equipped_outfit_hash = 0u;
};

[[nodiscard]] inline std::string format_hash64(uint64_t h) {
    char buf[24]{};
    std::snprintf(buf, sizeof(buf), "0x%016llX", static_cast<unsigned long long>(h));
    return buf;
}

[[nodiscard]] inline std::string format_hash32(uint32_t h) {
    char buf[16]{};
    std::snprintf(buf, sizeof(buf), "0x%08X", h);
    return buf;
}

[[nodiscard]] inline const char* lookup_known_prop_name(uint64_t hash64) noexcept {
    for (const auto& entry : kVerifiedPropCatalog) {
        if (entry.hash64 == hash64) {
            return entry.display_name;
        }
    }
    return "";
}

[[nodiscard]] inline const char* lookup_known_ped_name(uint64_t hash64) noexcept {
    for (const auto& entry : kVerifiedPedCatalog) {
        if (entry.hash64 == hash64) {
            return entry.display_name;
        }
    }
    return ped_catalog::lookup_ped_catalog_name(hash64);
}

[[nodiscard]] inline std::string_view trim_ascii_view(std::string_view raw) noexcept {
    while (!raw.empty() && std::isspace(static_cast<unsigned char>(raw.front()))) {
        raw.remove_prefix(1u);
    }
    while (!raw.empty() && std::isspace(static_cast<unsigned char>(raw.back()))) {
        raw.remove_suffix(1u);
    }
    return raw;
}

// Parses either a 64-bit hex hash ("0x..." / "0X...") or an ASCII model name (hashed via MM3-64).
// Returns false if input is empty or starts with 0x followed by invalid/empty hex digits.
[[nodiscard]] inline bool parse_model_name_or_hash64(std::string_view raw,
                                                     uint64_t& out_hash,
                                                     std::string& out_label) {
    out_hash = 0u;
    out_label.clear();
    const std::string_view trimmed = trim_ascii_view(raw);
    if (trimmed.empty()) {
        return false;
    }

    if (trimmed.size() >= 2u && trimmed[0] == '0' && (trimmed[1] == 'x' || trimmed[1] == 'X')) {
        const std::string_view hex = trimmed.substr(2u);
        if (hex.empty() || hex.size() > 16u) {
            return false;
        }
        uint64_t val = 0u;
        const auto res = std::from_chars(hex.data(), hex.data() + hex.size(), val, 16);
        if (res.ec != std::errc{} || res.ptr != hex.data() + hex.size() || val == 0u) {
            return false;
        }
        out_hash = val;
        const char* known_ped = lookup_known_ped_name(val);
        const char* known_prop = lookup_known_prop_name(val);
        if (known_ped[0] != '\0') {
            out_label = known_ped;
        } else if (known_prop[0] != '\0') {
            out_label = known_prop;
        } else {
            out_label = format_hash64(val);
        }
        return true;
    }

    out_hash = natives::model_hash64(trimmed);
    out_label.assign(trimmed.begin(), trimmed.end());
    return out_hash != 0u;
}

// Parses either a 32-bit hex hash ("0x..." / "0X...") or an ASCII name (hashed via JOAAT32).
[[nodiscard]] inline bool parse_hash32_or_name(std::string_view raw,
                                               uint32_t& out_hash,
                                               std::string& out_label) {
    out_hash = 0u;
    out_label.clear();
    const std::string_view trimmed = trim_ascii_view(raw);
    if (trimmed.empty()) {
        return false;
    }

    if (trimmed.size() >= 2u && trimmed[0] == '0' && (trimmed[1] == 'x' || trimmed[1] == 'X')) {
        const std::string_view hex = trimmed.substr(2u);
        if (hex.empty() || hex.size() > 8u) {
            return false;
        }
        uint32_t val = 0u;
        const auto res = std::from_chars(hex.data(), hex.data() + hex.size(), val, 16);
        if (res.ec != std::errc{} || res.ptr != hex.data() + hex.size() || val == 0u) {
            return false;
        }
        out_hash = val;
        out_label = format_hash32(val);
        return true;
    }

    out_hash = natives::joaat32(trimmed);
    out_label.assign(trimmed.begin(), trimmed.end());
    return out_hash != 0u;
}

// Pure AABB human-scale prop evaluator (credit: MIT joeplenty/menyoo-dx12).
// Rejects giant building/terrain shells (max_dim > 14.0m) and microscopic markers (max_dim < 0.08m).
// For CModelInfo-only entries (from_world_pool == false), restricts to [0.25m, 12.0m].
// Returns true iff accepted; assigns out_tier (0 = sweet-spot solid 0.55..4.5m prop, 1 = medium, 2 = large)
// and out_score (higher is preferred within the same tier).
[[nodiscard]] inline bool evaluate_human_scale_prop_aabb(float dx,
                                                         float dy,
                                                         float dz,
                                                         bool from_world_pool,
                                                         int& out_tier,
                                                         float& out_score) noexcept {
    out_tier = 2;
    out_score = 0.0f;
    if (!std::isfinite(dx) || !std::isfinite(dy) || !std::isfinite(dz) ||
        dx < 0.0f || dy < 0.0f || dz < 0.0f) {
        return false;
    }
    const float max_dim = std::max({dx, dy, dz});
    const float min_dim = std::min({dx, dy, dz});

    // Reject all giant building/terrain shells (> 14.0m) and microscopic/zero-AABB markers (< 0.08m).
    if (max_dim > 14.0f || max_dim < 0.08f) {
        return false;
    }
    // For CModelInfo fallback entries, tighten bounds to [0.25m, 12.0m].
    if (!from_world_pool && (max_dim < 0.25f || max_dim > 12.0f)) {
        return false;
    }

    if (max_dim >= 0.55f && max_dim <= 4.5f && min_dim >= 0.12f) {
        // Sweet-spot human-scale solid props (chairs, tables, crates, barrels, cones, barriers, lamps, planters).
        out_tier = 0;
        out_score = 100.0f - std::fabs(max_dim - 1.4f) * 18.0f + std::min(min_dim, 1.0f) * 20.0f;
        return true;
    }
    if (max_dim >= 0.25f && max_dim <= 7.0f) {
        out_tier = 1;
        out_score = 50.0f - std::fabs(max_dim - 1.2f) * 6.0f + std::min(min_dim, 0.5f) * 10.0f;
        return true;
    }
    out_tier = 2;
    out_score = 10.0f - max_dim * 0.5f;
    return true;
}

} // namespace vise_menu
