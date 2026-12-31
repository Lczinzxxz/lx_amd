#pragma once

#include <array>
#include <cmath>
#include <cstddef>

namespace vise_menu {

// Binary-verified Leonida playable map XY clamp bounds from game_scarlett_master.exe
// (0x142949508..0x142949532, docs/re-deep/scarlett-1.0.2.1-assets.json).
inline constexpr float kLeonidaMinX = -10156.0f;
inline constexpr float kLeonidaMaxX =   4712.0f;
inline constexpr float kLeonidaMinY =  -8574.0f;
inline constexpr float kLeonidaMaxY =  10742.0f;

[[nodiscard]] inline constexpr bool is_within_leonida_bounds(float x, float y) noexcept {
    return x >= kLeonidaMinX && x <= kLeonidaMaxX &&
           y >= kLeonidaMinY && y <= kLeonidaMaxY;
}

// Classifies an XY world coordinate into a VI 1.0.2.1 Leonida map region
// aligned with the binary-verified bounds and 27 landmarks below.
[[nodiscard]] inline const char* classify_leonida_region(float x, float y) noexcept {
    if (!std::isfinite(x) || !std::isfinite(y) || !is_within_leonida_bounds(x, y)) {
        return "Out of Bounds";
    }
    // Vice Keys (southern islands) & Vice Beach / East Bay strip
    if ((y <= -4500.0f && x >= -4500.0f) || (x >= 0.0f && y >= -4500.0f && y <= 2500.0f)) {
        return "Vice Beach / Keys";
    }
    // South Coast, Beaches & Grassrivers wetlands
    if (y < -2200.0f) {
        return "South Coast";
    }
    // Port Gellhorn & far western coastal sector
    if (x <= -5600.0f) {
        return "Port Gellhorn";
    }
    // Northern Leonida Highlands, Ambrosia corridor & Mt. Kalaga
    if (y >= 2400.0f) {
        return "Leonida Highlands";
    }
    // Central metro & Vice City core
    return "Vice City";
}

struct TeleportPreset {
    const char* name;
    const char* description;
    const char* tag;
    const char* section;
    float x;
    float y;
    float fallback_z;
    float heading;
    bool need_ground;
};

// All verified VI 1.0.2.1 Leonida landmarks & sky overlooks sourced directly from
// docs/re-deep/scarlett-1.0.2.1-assets.json (all dispatched via begin_ground_sweep_teleport).
inline constexpr std::array<TeleportPreset, 27> kTeleportPresets = {{
    // Vice City & Central Leonida (9)
    {
        "Vice City Central Coast",
        "Verified 1.0.2.1 surface anchor (-1102.21, 789.84, 4.38) with collision & ground probe.",
        "VICE",
        "vice_city",
        -1102.213f, 789.837f, 5.5f, 0.0f, true
    },
    {
        "Vice City Eastern Metro",
        "Verified 1.0.2.1 Eastern Metro anchor (-488.0, 1252.0, 5.5) with collision & ground probe.",
        "METRO",
        "vice_city",
        -488.0f, 1252.0f, 6.5f, 0.0f, true
    },
    {
        "Vice City Urban Overpass",
        "Verified 1.0.2.1 elevated urban structure (-1335.05, 628.4, 27.5) with ground probe.",
        "URBAN",
        "vice_city",
        -1335.05f, 628.4f, 28.0f, 0.0f, true
    },
    {
        "Vice City North",
        "Verified 1.0.2.1 Vice City North trigger (-1056.0, 1340.0, 5.0) with ground probe.",
        "NORTH",
        "vice_city",
        -1056.0f, 1340.0f, 6.5f, 0.0f, true
    },
    {
        "Vice City South (Portal A)",
        "Verified 1.0.2.1 South-Central portal (-1745.37, -1799.07, 5.4) with ground probe.",
        "SOUTH",
        "vice_city",
        -1745.37f, -1799.07f, 6.0f, 0.0f, true
    },
    {
        "Vice City South (Portal B)",
        "Verified 1.0.2.1 South-Central portal (-1738.35, -1789.55, 5.4) with ground probe.",
        "SOUTH",
        "vice_city",
        -1738.35f, -1789.55f, 6.0f, 0.0f, true
    },
    {
        "Vice Beach South / East Bay",
        "Verified 1.0.2.1 East Leonida reference (123.02, -1631.72, 0.0) with ground probe.",
        "BAY",
        "vice_city",
        123.02f, -1631.72f, 15.0f, 0.0f, true
    },
    {
        "Downtown High Tower (184m)",
        "Verified 1.0.2.1 Central-East tower (-16.9, -905.0, 184.0) with collision & ground probe.",
        "184m",
        "vice_city",
        -16.9f, -905.0f, 185.0f, 0.0f, true
    },
    {
        "West-Central Leonida",
        "Verified 1.0.2.1 West-Central prop site (-3864.0, 761.0, 5.0) with ground probe.",
        "WEST",
        "vice_city",
        -3864.0f, 761.0f, 6.5f, 0.0f, true
    },

    // Vice Keys (3)
    {
        "Vice Keys / Waterfront",
        "Live-verified 1.0.2.1 Vice Keys Waterfront (-2275.58, -5708.98, 4.33) with ground probe.",
        "KEYS",
        "vice_keys",
        -2275.58f, -5708.98f, 4.33f, 0.0f, true
    },
    {
        "Vice Keys North",
        "Verified 1.0.2.1 Vice Keys North trigger (-2307.0, -5498.0, 0.0) with ground probe.",
        "KEYS",
        "vice_keys",
        -2307.0f, -5498.0f, 10.0f, 0.0f, true
    },
    {
        "Vice Keys East Waterfront",
        "Verified 1.0.2.1 East Keys surface (-998.34, -5725.02, -0.11) with ground probe.",
        "KEYS",
        "vice_keys",
        -998.343f, -5725.017f, 4.0f, 0.0f, true
    },

    // South Coast & Grassrivers (3)
    {
        "South Coast / Beach",
        "Live-verified 1.0.2.1 South Coast Beach (-3066.57, -3686.25, 2.28) with ground probe.",
        "COAST",
        "south_coast",
        -3066.57f, -3686.25f, 2.28f, 0.0f, true
    },
    {
        "South Coast Southern Beach",
        "Verified 1.0.2.1 Southern Beach anchor (-2990.5, -4120.8, 2.6) with ground probe.",
        "COAST",
        "south_coast",
        -2990.5f, -4120.8f, 4.0f, 0.0f, true
    },
    {
        "West South Coast / Grassrivers",
        "Verified 1.0.2.1 Grassrivers edge (-4495.0, -3739.0, 5.0) with ground probe.",
        "SWAMP",
        "south_coast",
        -4495.0f, -3739.0f, 6.5f, 0.0f, true
    },

    // Port Gellhorn, Northwest & Northern Mountains (4)
    {
        "Ambrosia / Gellhorn Corridor",
        "Verified 1.0.2.1 Northern Inland corridor (-3028.18, 3960.15, 28.71) with ground probe.",
        "INLAND",
        "north_nw",
        -3028.18f, 3960.15f, 30.0f, 0.0f, true
    },
    {
        "Northwest Leonida Highlands",
        "Verified 1.0.2.1 NW Highlands (-5366.2, 3482.3, 66.8) with collision & ground probe.",
        "NW",
        "north_nw",
        -5366.2f, 3482.3f, 68.0f, 0.0f, true
    },
    {
        "Port Gellhorn / Far NW Facility",
        "Verified 1.0.2.1 Port Gellhorn facility (-6373.7, 3844.0, 16.6) with ground probe.",
        "PORT",
        "north_nw",
        -6373.7f, 3844.0f, 17.5f, 0.0f, true
    },
    {
        "Northern Mountains / Mt. Kalaga",
        "Verified 1.0.2.1 highest peak (-2868.0, 6081.0, 154.0) with collision & ground probe.",
        "154m",
        "north_nw",
        -2868.0f, 6081.0f, 156.0f, 0.0f, true
    },

    // Offshore & Deep Ocean (3)
    {
        "Southwest Deep Ocean",
        "Verified 1.0.2.1 SW offshore water (-8767.41, -6753.33, 5.0) with collision stream.",
        "OCEAN",
        "offshore",
        -8767.408f, -6753.329f, 5.0f, 0.0f, true
    },
    {
        "Northeast Offshore Water",
        "Verified 1.0.2.1 NE offshore water (845.29, 5491.24, 5.0) with collision stream.",
        "OCEAN",
        "offshore",
        845.288f, 5491.243f, 5.0f, 0.0f, true
    },
    {
        "Far West Deep Ocean",
        "Verified 1.0.2.1 Far West offshore water (-9674.64, 3353.85, 5.0) with collision stream.",
        "OCEAN",
        "offshore",
        -9674.64f, 3353.854f, 5.0f, 0.0f, true
    },

    // Sky Overlooks (5) — streamed collision at high altitude over verified landmarks
    {
        "Vice City Sky Overlook (350m)",
        "High-altitude collision-streamed overlook at Z = 350m above Vice City Central Coast.",
        "SKY",
        "sky",
        -1102.213f, 789.837f, 350.0f, 0.0f, false
    },
    {
        "Vice Keys Sky Overlook (350m)",
        "High-altitude collision-streamed overlook at Z = 350m above Vice Keys / Waterfront.",
        "SKY",
        "sky",
        -2275.58f, -5708.98f, 350.0f, 0.0f, false
    },
    {
        "South Coast Sky Overlook (350m)",
        "High-altitude collision-streamed overlook at Z = 350m above South Coast / Beach.",
        "SKY",
        "sky",
        -3066.57f, -3686.25f, 350.0f, 0.0f, false
    },
    {
        "Port Gellhorn Sky Overlook (350m)",
        "High-altitude collision-streamed overlook at Z = 350m above Port Gellhorn / NW.",
        "SKY",
        "sky",
        -6373.7f, 3844.0f, 350.0f, 0.0f, false
    },
    {
        "Mt. Kalaga Sky Overlook (450m)",
        "High-altitude collision-streamed overlook at Z = 450m above Northern Mountains.",
        "SKY",
        "sky",
        -2868.0f, 6081.0f, 450.0f, 0.0f, false
    },
}};

} // namespace vise_menu
