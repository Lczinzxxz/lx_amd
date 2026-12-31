#pragma once

#include <array>
#include <cstdint>
#include <cstdio>
#include <string>
#include <string_view>

namespace vise_menu {

// Binary-verified VI Xbox Series 1.0.2.1 (game_scarlett_master.exe) eExplosionTag
// entry from parEnumData @ 0x06DED4F0 / 0x061FA8F0 & lower JOAAT32 table @ 0x061FC9D0.
// Every entry below is dual-hash verified (case-sensitive + lowercase JOAAT32).
// Valid engine tag range is [-1, 67] (69 entries total, 59 dual-hash verified).
struct ExplosionTagEntry {
    int32_t id;
    const char* enum_name;
    const char* friendly_name;
    uint32_t joaat32_lower;
    uint32_t joaat32_cs;
};

inline constexpr int32_t kExplosionTagMin = -1;
inline constexpr int32_t kExplosionTagMax = 67;
inline constexpr int32_t kExplosionTagDefault = 38; // EXP_TAG_ROCKET

inline constexpr std::array<ExplosionTagEntry, 59> kVerifiedExplosionTags = {{
    {-1, "EXP_TAG_DONTCARE",              "Don't Care",             0xE3433327u, 0xD3D74313u},
    { 0, "EXP_TAG_GRENADE",               "Grenade",                0x8A81EE87u, 0x13DC33ECu},
    { 1, "EXP_TAG_STICKYBOMB",            "Sticky Bomb",            0x00776EE2u, 0xF0F69706u},
    { 2, "EXP_TAG_MOLOTOV",               "Molotov",                0xF06FF2EAu, 0x0B578639u},
    { 3, "EXP_TAG_MOLOTOV_VOLATILE",      "Molotov (Volatile)",     0x2EC815C6u, 0x237AD6D1u},
    { 4, "EXP_TAG_HI_OCTANE",             "Hi-Octane",              0x06A02001u, 0xA457C2C3u},
    { 5, "EXP_TAG_CAR",                   "Car",                    0x873EFA90u, 0xC032807Fu},
    { 6, "EXP_TAG_PLANE",                 "Plane",                  0x1EFAECAFu, 0xEEB11903u},
    { 7, "EXP_TAG_PETROL_PUMP",           "Petrol Pump",            0xF9C8CA18u, 0x9CCE071Au},
    { 8, "EXP_TAG_DIR_STEAM",             "Steam Jet",              0xA1DCCBA6u, 0x82BD573Au},
    { 9, "EXP_TAG_DIR_FLAME",             "Flame Jet",              0x68AB5E33u, 0x05AA20BFu},
    {10, "EXP_TAG_DIR_WATER_HYDRANT",     "Water Hydrant",          0x1FD48F6Au, 0x391F09A0u},
    {11, "EXP_TAG_BOAT",                  "Boat",                   0x78C99422u, 0x18E5B027u},
    {12, "EXP_TAG_BULLET",                "Bullet",                 0xC10B20E5u, 0xFAFFC1FBu},
    {13, "EXP_TAG_SMOKEGRENADE",          "Smoke Grenade",          0xF910656Eu, 0x451CADB6u},
    {14, "EXP_TAG_BZGAS",                 "BZ Gas",                 0x69BBC23Au, 0x7AA9D62Eu},
    {15, "EXP_TAG_GAS_CANISTER",          "Gas Canister",           0xC946D0BEu, 0xEC9102E1u},
    {16, "EXP_TAG_EXTINGUISHER",          "Extinguisher",           0x9D23C3A1u, 0xEC985201u},
    {17, "EXP_TAG_TRAIN",                 "Train",                  0x6DC5550Cu, 0xA4971D91u},
    {18, "EXP_TAG_DIR_FLAME_EXPLODE",     "Flame Jet (Explode)",    0xFFE56FF4u, 0xC1BB7242u},
    {19, "EXP_TAG_VEHICLE_BULLET",        "Vehicle Bullet",         0x64DB13C9u, 0x757DBF78u},
    {20, "EXP_TAG_BIRD_CRAP",             "Bird Crap",              0x9659A344u, 0xC72B5AC2u},
    {21, "EXP_TAG_FIREWORK",              "Firework",               0x41479092u, 0x6A4FC63Bu},
    {22, "EXP_TAG_TORPEDO",               "Torpedo",                0x9B90DFE7u, 0x86A27D05u},
    {23, "EXP_TAG_TORPEDO_UNDERWATER",    "Torpedo (Underwater)",   0x4E2AE8C4u, 0x69249A54u},
    {24, "EXP_TAG_LANTERN",               "Lantern",                0x46C9117Fu, 0x1CED662Cu},
    {25, "EXP_TAG_DYNAMITE",              "Dynamite",               0x1A5C656Fu, 0xCD997887u},
    {26, "EXP_TAG_DYNAMITESTACK",         "Dynamite Stack",         0x5D8C4E64u, 0x6135BCBCu},
    {27, "EXP_TAG_DYNAMITE_VOLATILE",     "Dynamite (Volatile)",    0xF07232C4u, 0x7C2E0CA8u},
    {28, "EXP_TAG_AIR_TANK",              "Air Tank",               0x2E39481Au, 0xC3BC304Au},
    {29, "EXP_TAG_PLACED_DYNAMITE",       "Placed Dynamite",        0x005FD230u, 0x8EEA5F84u},
    {30, "EXP_TAG_FIRE_ARROW",            "Fire Arrow",             0xFA6679A9u, 0x97149C4Eu},
    {31, "EXP_TAG_DYNAMITE_ARROW",        "Dynamite Arrow",         0x5C71F1DBu, 0x76A0F58Cu},
    {32, "EXP_TAG_PHOSPHOROUS_BULLET",    "Phosphorous Bullet",     0xEC8B6636u, 0x76F8F7ECu},
    {33, "EXP_TAG_LIGHTNING_STRIKE",      "Lightning Strike",       0xA17FF181u, 0x9B8FFD7Au},
    {34, "EXP_TAG_TRACKING_ARROW",        "Tracking Arrow",         0x35515F33u, 0x50225055u},
    {35, "EXP_TAG_MOTORBIKE",             "Motorbike",              0x152179D4u, 0x6084AD35u},
    {36, "EXP_TAG_DIR_GAS_CANISTER",      "Gas Canister Jet",       0xD26A85F8u, 0x346ECC21u},
    {37, "EXP_TAG_FLARE",                 "Flare",                  0x5E2703F4u, 0x477DBDA0u},
    {38, "EXP_TAG_ROCKET",                "Rocket",                 0x6E26E617u, 0x98D5FD8Fu},
    {39, "EXP_TAG_TANKER",                "Tanker",                 0x2FA09A72u, 0x4F9AE76Bu},
    {40, "EXP_TAG_TANK_SHELL",            "Tank Shell",             0x019B810Du, 0x57FF5A9Du},
    {41, "EXP_TAG_GAS_CANISTER_SMALL",    "Gas Canister (Small)",   0x778212F4u, 0xF97843DBu},
    {42, "EXP_TAG_GAS_CANISTER_MEDIUM",   "Gas Canister (Medium)",  0xB01363D5u, 0xC2814CB7u},
    {43, "EXP_TAG_GAS_CANISTER_LARGE",    "Gas Canister (Large)",   0x4447B630u, 0x180963D0u},
    {44, "EXP_TAG_PETROL_CAN",            "Petrol Can",             0x9B8A5FF0u, 0x1779E5DBu},
    {45, "EXP_TAG_TRUCK",                 "Truck",                  0x38C51930u, 0xAA609650u},
    {46, "EXP_TAG_EXTINGUISHER_FOAM",     "Extinguisher (Foam)",    0x8D3DF560u, 0x65B7AAD8u},
    {47, "EXP_TAG_EXTINGUISHER_POWDER",   "Extinguisher (Powder)",  0x8B3FEF78u, 0x5F4132F1u},
    {48, "EXP_TAG_EXTINGUISHER_WATER",    "Extinguisher (Water)",   0xD5C6D499u, 0xD1C0C6D6u},
    {52, "EXP_TAG_DIR_AIR",               "Air Jet",                0x1C21D624u, 0x62F7B621u},
    {53, "EXP_TAG_FLASHBANG",             "Flashbang",              0x58399629u, 0x1A2E46BFu},
    {54, "EXP_TAG_PROXIMITY_MINE",        "Proximity Mine",         0x80BB0799u, 0x6A47E497u},
    {55, "EXP_TAG_GAS_BARREL",            "Gas Barrel",             0x229EEB43u, 0x2F842C20u},
    {56, "EXP_TAG_HELI",                  "Helicopter",             0x3E28884Eu, 0x632E41DDu},
    {57, "EXP_TAG_CAR_ENGINE",            "Car Engine",             0x0087AC29u, 0x9404087Au},
    {58, "EXP_TAG_BREACHING_CHARGE",      "Breaching Charge",       0x92C7F1EBu, 0x9068E8A8u},
    {61, "EXP_TAG_CAR_ELECTRIC",          "Electric Car",           0xAE4BC719u, 0xB8B9F601u},
    {63, "EXP_TAG_DIR_WATER_HYDRANT_LOW", "Water Hydrant (Low)",    0x9112497Au, 0xA844C0E2u},
}};

[[nodiscard]] inline const ExplosionTagEntry* find_explosion_tag(int32_t id) noexcept {
    for (const auto& entry : kVerifiedExplosionTags) {
        if (entry.id == id) {
            return &entry;
        }
    }
    return nullptr;
}

[[nodiscard]] inline const ExplosionTagEntry* find_explosion_tag_by_name(std::string_view enum_name) noexcept {
    for (const auto& entry : kVerifiedExplosionTags) {
        if (std::string_view(entry.enum_name) == enum_name) {
            return &entry;
        }
    }
    return nullptr;
}

[[nodiscard]] inline std::string format_explosion_tag_label(int32_t id) {
    char buf[64]{};
    if (const auto* entry = find_explosion_tag(id)) {
        std::snprintf(buf, sizeof(buf), "%d: %s", entry->id, entry->friendly_name);
        return buf;
    }
    std::snprintf(buf, sizeof(buf), "%d: Uncracked Tag", id);
    return buf;
}

} // namespace vise_menu
