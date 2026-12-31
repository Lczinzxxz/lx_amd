#pragma once

#include "addon_index.hpp"
#include "anim_player.hpp"
#include "custom_anim_catalog.hpp"
#include "criminal_profile.hpp"
#include "criminal_record_logic.hpp"
#include "explosion_catalog.hpp"
#include "fast_run_hooks.hpp"
#include "freecam_photo.hpp"
#include "garage_store.hpp"
#include "input_nav.hpp"
#include "loadout_presets.hpp"
#include "luau_script_manager.hpp"
#include "menu_settings.hpp"
#include "save_protection.hpp"
#include "menu_ui.hpp"
#include "mission_replay.hpp"
#include "natives.hpp"
#include "object_ped_catalog.hpp"
#include "pause_quit_logic.hpp"
#include "ped_catalog_data.hpp"
#include "perf_profiler.hpp"
#include "plugin_menu_registry.hpp"
#include "prop_sets.hpp"
#include "protagonist_stats.hpp"
#include "relationship_logic.hpp"
#include "sandbox_toys.hpp"
#include "saved_locations.hpp"
#include "scarlett_runtime.hpp"
#include "tick_poll_guards.hpp"
#include "hid_gamepad.hpp"
#include "training_levels.hpp"
#include "vehicle_favorites.hpp"
#include "vehicle_spawn_timing.hpp"
#include "vehicle_tracker_logic.hpp"
#include "vehicle_handling.hpp"
#include "hover_preview.hpp"
#include "wardrobe_catalog_data.hpp"
#include "wardrobe_random.hpp"
#include "world_chaos_logic.hpp"
#include "animal_controls_logic.hpp"

#include <vise.hpp>

#include <atomic>
#include <chrono>
#include <cmath>
#include <cstdint>
#include <deque>
#include <filesystem>
#include <functional>
#include <memory>
#include <mutex>
#include <optional>
#include <string>
#include <string_view>
#include <unordered_map>
#include <vector>

namespace vise_menu {

// Vehicle Cannon launch pose. Spawn sits along the camera aim ray relative to
// camera height and upward aim pitch, with ground clearance so low cameras do
// not clip hulls into the road. A ray hit pulls the shell back so it does not
// embed in a wall, and a blocked muzzle lifts it instead of stacking hulls on Jason.
struct VehicleCannonLaunch {
    vise::Vec3 spawn_pos{};
    vise::Vec3 launch_dir{};
    float heading_rad = 0.0f;
};

[[nodiscard]] inline VehicleCannonLaunch compute_vehicle_cannon_launch(
    vise::Vec3 ped_pos, vise::Vec3 cam_pos, vise::Vec3 cam_rot_rad,
    float obstacle_dist = -1.0f) noexcept {
    constexpr float kAheadOfPed = 10.0f;
    constexpr float kMinGroundLift = 1.0f;
    constexpr float kHullClear = 4.5f;
    constexpr float kMinAhead = 6.0f;
    constexpr float kClearanceLift = 3.5f;
    constexpr float kMaxUpPitchRad = 1.22f; // ~70 deg max upward pitch

    const float yaw = std::isfinite(cam_rot_rad.z) ? cam_rot_rad.z : 0.0f;
    const float hx = -std::sin(yaw);
    const float hy = std::cos(yaw);

    // Downward aim flattens to horizontal so shells never drive into the ped;
    // upward aim raises both spawn height and launch trajectory along the camera ray.
    const float raw_pitch = std::isfinite(cam_rot_rad.x) ? cam_rot_rad.x : 0.0f;
    const float pitch = std::clamp(raw_pitch, 0.0f, kMaxUpPitchRad);
    const float cx = std::cos(pitch);
    vise::Vec3 aim{
        hx * cx,
        hy * cx,
        std::sin(pitch),
    };
    const float aim_len = std::sqrt(aim.x * aim.x + aim.y * aim.y + aim.z * aim.z);
    if (aim_len > 1.0e-4f) {
        aim.x /= aim_len;
        aim.y /= aim_len;
        aim.z /= aim_len;
    } else {
        aim = {hx, hy, 0.0f};
    }

    const bool cam_finite =
        std::isfinite(cam_pos.x) && std::isfinite(cam_pos.y) && std::isfinite(cam_pos.z);
    const float min_z = ped_pos.z + kMinGroundLift;

    VehicleCannonLaunch out{};
    if (cam_finite) {
        const float cam_to_ped_ahead =
            (ped_pos.x - cam_pos.x) * hx + (ped_pos.y - cam_pos.y) * hy;
        const float travel = std::max(0.0f, cam_to_ped_ahead) + kAheadOfPed;
        const vise::Vec3 on_ray{
            cam_pos.x + aim.x * travel,
            cam_pos.y + aim.y * travel,
            cam_pos.z + aim.z * travel,
        };
        const float ahead = (on_ray.x - ped_pos.x) * hx + (on_ray.y - ped_pos.y) * hy;
        const float ray_z = std::max(on_ray.z, min_z);
        const float above = ray_z - ped_pos.z;
        if (ahead >= kMinAhead || above >= kClearanceLift) {
            out.spawn_pos = {on_ray.x, on_ray.y, ray_z};
        } else {
            out.spawn_pos = {
                ped_pos.x + hx * kAheadOfPed,
                ped_pos.y + hy * kAheadOfPed,
                std::max(min_z, cam_pos.z + aim.z * kAheadOfPed),
            };
        }
    } else {
        out.spawn_pos = {
            ped_pos.x + hx * kAheadOfPed,
            ped_pos.y + hy * kAheadOfPed,
            std::max(min_z, ped_pos.z + kMinGroundLift + aim.z * kAheadOfPed),
        };
    }
    out.launch_dir = aim;
    out.heading_rad = std::atan2(-hx, hy);

    // obstacle_dist is metres from the camera along the aim. Pull the spawn
    // back to hull-clear of that hit. If that point is still on the ped, lift
    // over them and clip XY so the shell stays in front of the wall.
    if (cam_finite && std::isfinite(obstacle_dist) && obstacle_dist > 1.0f) {
        const float safe_along = std::max(0.75f, obstacle_dist - kHullClear);
        const auto along_from_cam = [&](vise::Vec3 p) noexcept {
            return (p.x - cam_pos.x) * aim.x +
                   (p.y - cam_pos.y) * aim.y +
                   (p.z - cam_pos.z) * aim.z;
        };
        if (along_from_cam(out.spawn_pos) > safe_along) {
            const vise::Vec3 pulled{
                cam_pos.x + aim.x * safe_along,
                cam_pos.y + aim.y * safe_along,
                std::max(cam_pos.z + aim.z * safe_along, min_z),
            };
            const float pulled_ahead =
                (pulled.x - ped_pos.x) * hx + (pulled.y - ped_pos.y) * hy;
            if (pulled_ahead >= kMinAhead || (pulled.z - ped_pos.z) >= kClearanceLift) {
                out.spawn_pos = pulled;
            } else {
                const vise::Vec3 high{
                    ped_pos.x + hx * kMinAhead,
                    ped_pos.y + hy * kMinAhead,
                    std::max(ped_pos.z + kClearanceLift, cam_pos.z + aim.z * kMinAhead),
                };
                if (along_from_cam(high) > safe_along) {
                    out.spawn_pos = {
                        cam_pos.x + aim.x * safe_along,
                        cam_pos.y + aim.y * safe_along,
                        high.z,
                    };
                } else {
                    out.spawn_pos = high;
                }
            }
        }
    }
    return out;
}

inline constexpr float kMinSafeTimeScale     = 0.05f; // Never pass 0.0f (locks g_TimeScaleLocked @ 0x098F8278)
inline constexpr float kMaxSafeTimeScale     = 1.0f;
inline constexpr float kMinFreecamFovDeg     = kFreecamFovMinDeg;
inline constexpr float kMaxFreecamFovDeg     = kFreecamFovMaxDeg;
inline constexpr float kMinFreecamSpeedMult  = kFreecamSpeedMultMin;
inline constexpr float kMaxFreecamSpeedMult  = kFreecamSpeedMultMax;
inline constexpr float kMinFirstPersonFovDeg = 50.0f;
inline constexpr float kMaxFirstPersonFovDeg = 110.0f;
inline constexpr float kMinFirstPersonForwardOffset = -0.20f;
inline constexpr float kMaxFirstPersonForwardOffset = 0.40f;
inline constexpr float kMinFirstPersonHeightOffset  = -0.25f;
inline constexpr float kMaxFirstPersonHeightOffset  = 0.25f;
inline constexpr float kMinCarryThrowSpeed          = 15.0f;
inline constexpr float kMaxCarryThrowSpeed          = 80.0f;
inline constexpr float kDefaultCarryThrowSpeed      = 40.0f;
inline constexpr float kMinCarryHoldDistance        = 3.0f;
inline constexpr float kMaxCarryHoldDistance        = 15.0f;
inline constexpr float kDefaultCarryHoldDistance    = 5.0f;
inline constexpr std::array<float, 4> kClearAreaRadii = {
    25.0f, 50.0f, 100.0f, 200.0f,
};
inline constexpr std::array<float, 4> kSlowMoTimeScalePresets = {
    1.0f, 0.5f, 0.25f, 0.1f,
};

enum class ClearAreaMode : int {
    Everything = 0,
    Vehicles   = 1,
    Peds       = 2,
};

struct ClearAreaResult {
    int peds_removed = 0;
    int vehicles_removed = 0;
    int kept_protected = 0;
};

[[nodiscard]] inline float sanitize_time_scale(float value) noexcept {
    if (!std::isfinite(value)) {
        return kMaxSafeTimeScale;
    }
    return std::clamp(value, kMinSafeTimeScale, kMaxSafeTimeScale);
}

[[nodiscard]] inline float sanitize_freecam_fov(float value) noexcept {
    if (!std::isfinite(value)) {
        return 60.0f;
    }
    return std::clamp(value, kMinFreecamFovDeg, kMaxFreecamFovDeg);
}

[[nodiscard]] inline float sanitize_freecam_speed_mult(float value) noexcept {
    if (!std::isfinite(value)) {
        return 1.0f;
    }
    return std::clamp(value, kMinFreecamSpeedMult, kMaxFreecamSpeedMult);
}

[[nodiscard]] inline float sanitize_first_person_fov(float value) noexcept {
    if (!std::isfinite(value)) {
        return 75.0f;
    }
    return std::clamp(value, kMinFirstPersonFovDeg, kMaxFirstPersonFovDeg);
}

[[nodiscard]] inline float sanitize_first_person_forward(float value) noexcept {
    if (!std::isfinite(value)) {
        return 0.16f;
    }
    return std::clamp(value, kMinFirstPersonForwardOffset, kMaxFirstPersonForwardOffset);
}

[[nodiscard]] inline float sanitize_first_person_height(float value) noexcept {
    if (!std::isfinite(value)) {
        return 0.06f;
    }
    return std::clamp(value, kMinFirstPersonHeightOffset, kMaxFirstPersonHeightOffset);
}

[[nodiscard]] inline float sanitize_carry_throw_speed(float value) noexcept {
    if (!std::isfinite(value)) {
        return kDefaultCarryThrowSpeed;
    }
    return std::clamp(value, kMinCarryThrowSpeed, kMaxCarryThrowSpeed);
}

[[nodiscard]] inline float sanitize_carry_hold_distance(float value) noexcept {
    if (!std::isfinite(value)) {
        return kDefaultCarryHoldDistance;
    }
    return std::clamp(value, kMinCarryHoldDistance, kMaxCarryHoldDistance);
}

[[nodiscard]] inline int time_scale_to_preset_index(float value) noexcept {
    const float clamped = sanitize_time_scale(value);
    int best_idx = 0;
    float best_diff = 999.0f;
    for (std::size_t i = 0u; i < kSlowMoTimeScalePresets.size(); ++i) {
        const float diff = std::fabs(clamped - kSlowMoTimeScalePresets[i]);
        if (diff < best_diff) {
            best_diff = diff;
            best_idx = static_cast<int>(i);
        }
    }
    return best_idx;
}

struct WeaponKitItem {
    uint32_t key;
    const char* display;
    uint32_t ammo;
};

struct WeaponKitDef {
    const char* name;
    const char* description;
    const char* badge;
    std::array<WeaponKitItem, 4> items;
};

// 100% verified VI 1.0.2.1 weapon keys from kWeaponCatalog.
inline constexpr std::array<WeaponKitDef, 4> kCuratedWeaponKits = {{
    {
        "Vice Starter Kit",
        "Balanced street loadout: Klose K17, Vom Feuer VF5 SMG, Girardi AZ1200 shotgun, and Combat Knife.",
        "4 Weapons",
        {{
            {0x5875B5DCu, "Klose K17",      120u},
            {0x9B877501u, "Vom Feuer VF5",  250u},
            {0x2E40179Cu, "Girardi AZ1200",  80u},
            {0x4969611Cu, "Combat Knife",     1u},
        }}
    },
    {
        "Tactical Assault Kit",
        "Precision combat kit: Duke 556, Hillinger M306 TMR, Klose K17 MCD, and Frag Grenades.",
        "4 Weapons",
        {{
            {0x298D4E30u, "Duke 556",           240u},
            {0xCF339C0Du, "Hillinger M306 TMR", 180u},
            {0x58A6DAA2u, "Klose K17 MCD",      150u},
            {0xC24E18BFu, "Frag Grenade",        10u},
        }}
    },
    {
        "Heavy Chaos Kit",
        "Maximum firepower: AdB M350 Combat MG, Hauners H-AT RPG, Deever Tech GLR40, and Sticky Bombs.",
        "4 Weapons",
        {{
            {0xD1882243u, "AdB M350 Combat MG", 300u},
            {0x1FEF3CBDu, "Hauners H-AT RPG",    20u},
            {0x7115D13Au, "Deever Tech GLR40",   20u},
            {0x25EAE03Cu, "Sticky Bomb",         10u},
        }}
    },
    {
        "Stealth Kit",
        "Covert recon kit: Schlamm DRX pistol, AdB PD-90 SMG, Fairview FF-SR sniper, and Flash Grenades.",
        "4 Weapons",
        {{
            {0x9FCAD864u, "Schlamm DRX",    120u},
            {0x78F78BADu, "AdB PD-90",      250u},
            {0x2F824957u, "Fairview FF-SR",  60u},
            {0x82ACE2D4u, "Flash Grenade",   10u},
        }}
    },
}};

struct WeaponLoadoutDef {
    const char* name;
    const char* description;
    const char* badge;
    std::array<WeaponKitItem, 5> items;
};

// 100% verified VI 1.0.2.1 1-click Weapon Loadout Presets (every hash verified in kWeaponCatalog).
inline constexpr std::array<WeaponLoadoutDef, 4> kWeaponLoadoutPresets = {{
    {
        "Street Starter",
        "Everyday Leonida loadout: Klose K17, Vom Feuer VF5, Girardi AZ1200, Combat Knife, and Molotovs.",
        "5 Weapons",
        {{
            {0x5875B5DCu, "Klose K17",       120u},
            {0x9B877501u, "Vom Feuer VF5",   250u},
            {0x2E40179Cu, "Girardi AZ1200",   80u},
            {0x4969611Cu, "Combat Knife",      1u},
            {0x517AB3F0u, "Molotov",          10u},
        }}
    },
    {
        "Tactical SWAT",
        "Breach & clear loadout: Duke 556, Goodwin Comshot 12, Klose K17 MCD, Baton, and Flash Grenades.",
        "5 Weapons",
        {{
            {0x298D4E30u, "Duke 556",           240u},
            {0x8A47693Cu, "Goodwin Comshot 12",  80u},
            {0x58A6DAA2u, "Klose K17 MCD",      150u},
            {0x304358EDu, "Baton",                1u},
            {0x82ACE2D4u, "Flash Grenade",       10u},
        }}
    },
    {
        "Heavy Firepower",
        "All-out firepower: AdB M350 Combat MG, Hauners H-AT RPG, Wortham WCR1, Sledgehammer, and Sticky Bombs.",
        "5 Weapons",
        {{
            {0xD1882243u, "AdB M350 Combat MG", 300u},
            {0x1FEF3CBDu, "Hauners H-AT RPG",    20u},
            {0x40C2BFB8u, "Wortham WCR1",        90u},
            {0x027DF103u, "Sledgehammer",         1u},
            {0x25EAE03Cu, "Sticky Bomb",         10u},
        }}
    },
    {
        "Stealth Ops",
        "Silent recon loadout: Fairview FF-SR, AdB PD-90, Schlamm DRX, Hunting Knife, and Flash Grenades.",
        "5 Weapons",
        {{
            {0x2F824957u, "Fairview FF-SR",  60u},
            {0x78F78BADu, "AdB PD-90",      250u},
            {0x9FCAD864u, "Schlamm DRX",    120u},
            {0x6B992EEEu, "Hunting Knife",    1u},
            {0x82ACE2D4u, "Flash Grenade",   10u},
        }}
    },
}};

struct AtmospherePresetDef {
    const char* name;
    const char* description;
    const char* badge;
    int32_t hour;
    int32_t minute;
    const char* weather_name;
    const char* fallback_weather_name;
    int beaufort_scale;
};

inline constexpr std::array<AtmospherePresetDef, 4> kAtmospherePresets = {{
    {
        "Vice Sunset",
        "18:30 golden dusk + Clear sky + calm ocean waves (Beaufort 1).",
        "18:30 | Clear",
        18, 30, "clear", "sunny", 1
    },
    {
        "Neon Midnight Storm",
        "01:00 midnight + Thunder storm + rough ocean swells (Beaufort 7).",
        "01:00 | Thunder",
        1, 0, "thunder", "rain", 7
    },
    {
        "Golden Sunrise",
        "06:30 sunrise + Sunny sky + light breeze waves (Beaufort 2).",
        "06:30 | Sunny",
        6, 30, "sunny", "clear", 2
    },
    {
        "Tropical Hurricane",
        "15:00 tropical storm + Hurricane/Rain + violent Beaufort 11 ocean waves.",
        "15:00 | Beaufort 11",
        15, 0, "hurricane", "rain", 11
    },
}};

struct PedQuickPickDef {
    const char* display_name;
    const char* model_name;
    uint64_t model_hash64;
    const char* badge;
    bool is_animal;
};

// 100% verified VI 1.0.2.1 quick-pick ped models present in ped_catalog::kPedCatalog.
inline constexpr std::array<PedQuickPickDef, 22> kPedQuickPicks = {{
    // Animals & Wildlife (14)
    {"American Bullfrog",         "cra_frog_bullamerican_m_00",        0xE5AC21F019D0FEABULL, "ANIMAL",   true},
    {"Cane Toad",                 "cra_toad_cane_m_00",                0x1D114E22446C969DULL, "ANIMAL",   true},
    {"American Alligator",        "crr_alligator_american_m_02",       0xCC163C23E5B4C53AULL, "ANIMAL",   true},
    {"Two-Headed Alligator",      "crr_alligator_twohead_m_00",        0x16CE78044EED2B21ULL, "ANIMAL",   true},
    {"Mutated Crocodile",         "crr_crocodile_mutated_m_00",        0x261B04D6FAF12141ULL, "ANIMAL",   true},
    {"Bull Shark",                "crf_shark_bull_m_00",               0x849096680F879F41ULL, "MARINE",   true},
    {"Great Hammerhead Shark",    "crf_shark_hammerheadgreat_m_00",    0x617DEE7EADF9B4E4ULL, "MARINE",   true},
    {"Orca Whale",                "crm_whale_orca_m_00",               0x32AB66A590F10B28ULL, "MARINE",   true},
    {"Florida Manatee",           "crm_manatee_florida_m_00",          0x41DB242711A2662CULL, "MARINE",   true},
    {"Common Dolphin",            "crm_dolphin_shortbeakedcommon_m_00",0xB232025905F80B59ULL, "MARINE",   true},
    {"White-Tailed Deer",         "crm_deer_agh_m_00",                 0xF66D786383A564C6ULL, "WILDLIFE", true},
    {"Nine-Banded Armadillo",     "crm_armadillo_ninebanded_m_00",     0xB2C77AE94D15791CULL, "WILDLIFE", true},
    {"Green Iguana",              "crr_iguana_green_m_01",             0x6C1530B04FACC889ULL, "ANIMAL",   true},
    {"Northern Mockingbird",      "crb_mockingbird_northern_m_00",     0x7FAA4948BF9821A5ULL, "BIRD",     true},
    // Police, SWAT & First Responders (8)
    {"Vice City Police Officer",  "s_m_x_vc_policedispatch_00",        0x905A787467808668ULL, "POLICE",   false},
    {"Vice Beach Police (Female)","s_f_x_vb_policebeach_00",           0xF9F15F93B83EE75DULL, "POLICE",   false},
    {"Armored SWAT",              "s_m_x_aa_armoredswat_00",           0xE30935864A8FDB5AULL, "SWAT",     false},
    {"Park Ranger",               "s_m_x_aa_parkranger_00",            0xA5624D7F943BF2D0ULL, "LAW",      false},
    {"Vice-Dale Firefighter",     "s_m_x_vd_firefighteruniform_00",    0x49CBEA11ECC603FCULL, "FIRE",     false},
    {"Paramedic / EMT",           "s_m_x_aa_emt_00",                   0x903978ED51A7B94AULL, "EMS",      false},
    {"Coast Guard Tactical",      "s_m_x_aa_coastguardtacticalheavy_00",0xBE4BEFBBA7BE8A4DULL,"USCG",     false},
    {"Navy Pilot",                "s_m_x_aa_navypilot_00",             0x6CDD53B4F85A54FCULL, "PILOT",    false},
}};

struct QuickHotkeyBindings {
    int noclip_vk = 0;      // 0 = Off (opt-in)
    int freecam_vk = 0;     // 0 = Off (opt-in)
    int waypoint_tp_vk = 0; // 0 = Off (opt-in)
    int heal_vk = 0;        // 0 = Off (opt-in)
    int firstperson_vk = 0; // 0 = Off (opt-in)
};

struct LiveDiagnosticsSnapshot {
    bool natives_ready = false;
    uint32_t protagonist_hash = 0u;
    std::string protagonist_name;
    float player_x = 0.0f;
    float player_y = 0.0f;
    float player_z = 0.0f;
    float heading_rad = 0.0f;
    bool in_vehicle = false;
    uint64_t vehicle_model_hash = 0u;
    std::string vehicle_display_name;
    float speed_kmh = 0.0f;
    float engine_rpm = -1.0f; // >= 0.0f when valid (GET_VEHICLE_ENVEFF_SCALE avg RPM, -1.0f unavailable)
    float engine_health_pct = 0.0f;
    float fuel_pct = -1.0f; // [0..100] when valid, < 0 when unavailable
    std::string license_plate_text; // Live CPlateData decoded text (empty when unavailable)
    int wanted_level = 0;
    uint32_t radio_station_hash = 0u;
    std::size_t active_luau_scripts = 0u;
    std::size_t active_luau_limit = kLuauActiveScriptLimit;
    std::string zone_name;          // Live Leonida region / area name
    uint32_t street_hash = 0u;      // Live PATH::GET_STREET_NAME_AT_COORD street hash
    uint32_t crossing_hash = 0u;    // Live PATH::GET_STREET_NAME_AT_COORD crossing hash
    bool on_road = false;           // Live PATH::IS_POINT_ON_ROAD
    float road_speed_limit_mph = -1.0f; // Live PATH::_GET_ROAD_NODE_SPEED_LIMIT (MPH, < 0 unavailable)
    GamepadKind active_gamepad_kind = GamepadKind::None;
    GamepadBackend active_gamepad_backend = GamepadBackend::None;
    std::string active_gamepad_name;
    int64_t wallet_cash = -1;       // Live VISE::_ADD_CASH(wallet, 0) balance (< 0 unavailable)
    int64_t bank_cash = -1;         // Live VISE::_ADD_CASH(bank, 0) balance (< 0 unavailable)
    int64_t stash_cash = -1;        // Live VISE::_ADD_CASH(stash, 0) balance (< 0 unavailable)
};

struct TrainerRuntimeExt;

// Clean-room VI 1.0.2.1 trainer engine.
// All native invocations happen strictly inside on_script_tick() / shutdown_restore()
// on the game script thread. UI callbacks enqueue actions onto a thread-safe deque.
class Trainer {
public:
    Trainer();
    ~Trainer();

    Trainer(const Trainer&) = delete;
    Trainer& operator=(const Trainer&) = delete;

    void attach_host(const vise_host_api_v1* host);
    void detach_host();

    void set_toast_sink(std::function<void(std::string)> sink);
    void set_settings_sink(std::function<void(const MenuSettings&)> sink);

    // Must run strictly on VISE's game script thread.
    void on_script_tick(double dt_seconds);
    void warn_if_waiting_for_script();

    // Restores temporary player/entity/world states cleanly on unload.
    void shutdown_restore();
    [[nodiscard]] bool has_pinned_async_tasks() const noexcept;

    // Thread-safe page builder invoked by MenuUi on the overlay render thread.
    [[nodiscard]] MenuPage build_page(const std::string& menu_id);

    // Thread-safe HUD & live diagnostics snapshots read by MenuUi / Misc -> Live Diagnostics.
    [[nodiscard]] HudState hud_snapshot() const;
    [[nodiscard]] LiveDiagnosticsSnapshot diagnostics_snapshot() const;

    // Thread-safe quick hotkey triggers (opt-in bindings default Off = 0).
    void trigger_quick_waypoint();
    void trigger_quick_noclip_toggle();
    void trigger_quick_freecam_toggle();
    void trigger_quick_heal_and_repair();
    void trigger_quick_first_person_toggle();
    void set_noclip_enabled(bool enabled);
    void set_freecam_enabled(bool enabled, bool photo_mode_label = false);
    void set_first_person_enabled(bool enabled);
    void set_show_bookmark_blips(bool enabled);
    void set_tag_spawned_vehicles_blip(bool enabled);
    [[nodiscard]] bool show_bookmark_blips_enabled() const noexcept;
    [[nodiscard]] bool tag_spawned_vehicles_blip_enabled() const noexcept;
    [[nodiscard]] QuickHotkeyBindings quick_hotkeys() const;
    void set_quick_hotkeys(const QuickHotkeyBindings& bindings);

    // Row key bindings (issue #219): a key or Ctrl/Alt/Shift chord runs any
    // action or toggle row. Off and empty by default; stored in
    // vise-menu-settings.json. The overlay thread fires them (see plugin_entry).
    [[nodiscard]] RowKeyBindingSet row_key_bindings() const;
    [[nodiscard]] std::uint64_t row_key_bindings_revision() const noexcept;
    void set_row_key_bindings_enabled(bool enabled);
    // Checks conflicts (menu key, Quick Hotkeys, other rows), then stores or refuses.
    RowBindCheck bind_row_key(const std::string& row_id, const std::string& label, const KeyChord& chord);
    bool clear_row_key_binding(const std::string& row_id);
    void cycle_row_key_binding_condition(const std::string& row_id);
    void clear_all_row_key_bindings();
    // Startup toggles: rows switched ON once per launch by the overlay thread.
    [[nodiscard]] std::vector<StartupToggle> startup_toggles() const;
    [[nodiscard]] bool is_startup_pinned(std::string_view row_id) const;
    void toggle_startup_pin(const StartupToggle& row);
    [[nodiscard]] bool is_game_foreground() const noexcept;
    // Thread-safe query for menu_ext ABI 1.3 (`get_row_toggle_state`).
    [[nodiscard]] vise_status_t get_row_toggle_state(std::string_view row_id, bool& out_enabled);
    // Live local control pipe status published by plugin_entry for Settings -> Key Bindings.
    void set_control_pipe_status(bool active, std::string error = {});
    [[nodiscard]] bool control_pipe_active() const noexcept;
    [[nodiscard]] std::string control_pipe_error() const;

    // Thread-safe overlay UI input state (used to suppress Freecam hotkeys during menu search).
    void set_menu_input_state(bool menu_open, bool search_active) noexcept;
    [[nodiscard]] bool game_paused() const noexcept;
    void resume_game() noexcept;
    // Overlay thread publishes the page currently on screen. The script thread
    // uses it to skip story-node polling on every other menu.
    void set_open_menu_page(std::string_view page_id);
    void set_hover_preview_selection(HoverPreviewSelection selection);
    void note_dev_state_requested() noexcept;
    [[nodiscard]] std::string dev_state_json() const;
    void set_active_gamepad_info(GamepadKind kind, GamepadBackend backend, std::string device_name);
    [[nodiscard]] GamepadKind active_gamepad_kind() const noexcept;
    [[nodiscard]] GamepadBackend active_gamepad_backend() const noexcept;
    [[nodiscard]] std::string active_controller_diag_text() const;
    [[nodiscard]] bool is_menu_search_active() const noexcept;
    [[nodiscard]] bool is_freecam_active() const noexcept;
    [[nodiscard]] bool is_first_person_active() const noexcept;
    [[nodiscard]] std::vector<uint32_t> saved_weapon_loadout_snapshot() const;

    // Thread-safe recent vehicle spawn history helpers (last 10 spawned vehicles).
    void record_recent_vehicle_spawn(std::string_view model, std::string_view display_name,
                                     uint32_t factory_preset = 0u);
    [[nodiscard]] std::vector<RecentVehicleEntry> recent_vehicle_spawns() const;

    // Persistent trainer settings & custom teleport bookmarks (vise-menu-settings.json next to vise-menu.asi).
    void set_settings_file_path(std::filesystem::path path);
    [[nodiscard]] std::filesystem::path settings_file_path() const;

    MenuSettings load_settings();
    bool save_settings(const MenuSettings& settings);
    bool save_profile();
    void reset_settings_to_defaults();
    void set_menu_settings(const MenuSettings& settings);
    [[nodiscard]] MenuSettings menu_settings() const;
    // [vise] update_reminder in vise.ini, applied live through VISE::_SET_UPDATE_REMINDER.
    [[nodiscard]] bool update_reminder_enabled() const;
    void set_update_reminder_enabled(bool enabled);
    [[nodiscard]] std::vector<CustomBookmark> custom_bookmarks() const;

    void set_saved_locations_file_path(std::filesystem::path path);
    bool load_saved_locations();
    bool save_saved_locations() const;
    [[nodiscard]] std::vector<SavedLocation> saved_locations() const;

    void set_favorites_file_path(std::filesystem::path path);
    bool load_favorites();
    bool save_favorites() const;

    void set_loadouts_file_path(std::filesystem::path path);
    bool load_loadouts();
    bool save_loadouts() const;
    [[nodiscard]] std::vector<LoadoutPreset> loadout_presets() const;
    [[nodiscard]] bool has_pre_swap_spot() const;

    // Optional override for isolated testing; defaults to global_plugin_menu_registry().
    void set_extension_registry(PluginMenuRegistry* registry) noexcept;
    [[nodiscard]] PluginMenuRegistry& extension_registry() const noexcept;

    // -----------------------------------------------------------------------
    // Object Spawner (thread-safe; dispatches native work onto script tick)
    // -----------------------------------------------------------------------
    void set_object_spawn_options(const ObjectSpawnOptions& opts);
    [[nodiscard]] ObjectSpawnOptions object_spawn_options() const;

    void spawn_object_by_hash(uint64_t hash64, const std::string& label, bool place_on_ground, bool dynamic);
    void spawn_object_by_hash(uint64_t hash64, const std::string& label, bool place_on_ground, bool dynamic, bool spawn_frozen);
    void spawn_object_by_name(const std::string& name_or_hex);

    void object_bring_to_player(std::size_t idx);
    void object_teleport_to(std::size_t idx);
    void object_place_on_ground(std::size_t idx);
    void object_toggle_freeze(std::size_t idx);
    void object_toggle_collision(std::size_t idx);
    void object_toggle_visible(std::size_t idx);
    void object_nudge(std::size_t idx, float dx, float dy, float dz);
    void object_rotate(std::size_t idx, float dpitch_deg, float droll_deg, float dyaw_deg);
    void object_attach_to_player(std::size_t idx);
    void object_detach(std::size_t idx);
    void object_delete(std::size_t idx);
    void object_delete_all();
    void refresh_live_object_models();
    void ensure_live_object_models_loaded();

    [[nodiscard]] std::vector<SpawnedObjectEntry> spawned_objects_snapshot() const;
    [[nodiscard]] std::vector<LiveModelEntry> live_object_models_snapshot() const;
    [[nodiscard]] std::size_t live_object_models_count() const;

    // -----------------------------------------------------------------------
    // Manual Ped Model Changer (Crash-free TLS task-token spawner + 2,530 named peds)
    // -----------------------------------------------------------------------
    void change_player_model_hash(uint64_t hash64, const std::string& label);
    void change_player_model_name(const std::string& name_or_hex);
    void become_nearest_npc(bool copy_outfit = true);
    void refresh_nearby_npcs();
    void become_nearby_npc(std::size_t idx, bool copy_outfit = true);
    void teleport_to_nearby_npc(std::size_t idx);
    void bring_nearby_npc(std::size_t idx);
    void heal_nearby_npc(std::size_t idx);
    void spawn_nearby_npc_as_bodyguard(std::size_t idx);
    void begin_bodyguard_spawn_on_tick(vise::NativeHandle ped, uint64_t model_hash64,
                                       const std::string& label, vise::NativeHandle source_outfit_ped = {});
    void spawn_bodyguard_by_hash(uint64_t model_hash64, const std::string& label,
                                 vise::NativeHandle source_outfit_ped = {});
    void spawn_bodyguard_by_name(const std::string& raw_input);
    void begin_npc_spawn_on_tick(vise::NativeHandle ped, uint64_t model_hash64,
                                 const std::string& label);
    void spawn_npc_by_hash(uint64_t model_hash64, const std::string& label);
    void spawn_npc_by_name(const std::string& raw_input);
    void delete_nearby_npc(std::size_t idx);
    void refresh_live_ped_models();
    void validate_ped_category(std::size_t category_idx);
    void set_ped_show_all_models(bool show_all);
    [[nodiscard]] bool ped_show_all_models() const;
    void restore_original_protagonist();
    void restore_protagonist(bool lucia);
    void restore_character_failsafe();

    [[nodiscard]] std::vector<NearbyPedEntry> nearby_npcs_snapshot() const;
    [[nodiscard]] std::vector<LiveModelEntry> live_ped_models_snapshot() const;
    [[nodiscard]] uint64_t current_player_model_hash() const;

    // -----------------------------------------------------------------------
    // Character Customizer & Wardrobe (6,311 named items across 43 categories + COutfitManager)
    // -----------------------------------------------------------------------
    void refresh_player_wardrobe(bool silent = false);
    void equip_catalog_wardrobe_item(uint32_t item_hash, const std::string& label, bool equip_on);
    void set_wardrobe_show_all_genders(bool show_all);
    [[nodiscard]] bool wardrobe_show_all_genders() const;
    [[nodiscard]] bool wardrobe_is_male() const;
    // Random outfit (idea credit: Menyoo DX12 "Randomize Outfit (Full Reroll)", MIT).
    void randomize_wardrobe_outfit(uint32_t slot_mask);
    void set_wardrobe_random_slot_locked(std::size_t slot, bool locked);
    [[nodiscard]] uint32_t wardrobe_random_lock_mask() const;

    void copy_outfit_from_nearest_npc();
    void copy_outfit_from_nearby_npc(std::size_t idx);
    void apply_outfit_preset(uint32_t preset_hash, const std::string& label);
    void equip_wardrobe_item(uint32_t item_hash, const std::string& label, uint32_t variant_hash = 0u);
    void remove_wardrobe_item(uint32_t item_hash, const std::string& label = {});
    void remove_wardrobe_tag(uint32_t tag_hash, const std::string& label = {});
    void reset_default_protagonist_outfit();
    void save_outfit_snapshot();
    void apply_saved_outfit_snapshot();
    void refresh_live_wardrobe_catalog();

    void set_outfit_dirt_level(float level);
    void set_outfit_wetness_level(float level);
    void set_hair_wetness_level(float level);
    void set_ped_sweat_level(float level);
    void clean_character_all();
    void knock_off_ped_props(bool hat = true, bool glasses = true, bool helmet = true);
    void reset_ped_props_visibility();
    void set_facial_mood(int idx);

    [[nodiscard]] std::vector<LiveOutfitPresetEntry> live_outfit_presets_snapshot() const;
    [[nodiscard]] std::vector<LiveWardrobeItemEntry> live_wardrobe_items_snapshot() const;

    // Live plugin performance profiler snapshot & peak reset.
    [[nodiscard]] PerfProfilerSnapshot perf_snapshot() const { return perf_profiler_.snapshot(); }
    void reset_perf_peaks() noexcept { perf_profiler_.reset_peaks(); }
    [[nodiscard]] WardrobeGroomingState wardrobe_state_snapshot() const;

    // Core gameplay toggle persistence & Fun Guns helpers.
    void set_save_toggles_enabled(bool enabled);
    [[nodiscard]] bool save_toggles_enabled() const;
    void set_vehicle_cannon_model_index(int idx);
    [[nodiscard]] int vehicle_cannon_model_index() const;
    void set_vehicle_cannon_launch_speed(float speed_mps);
    [[nodiscard]] float vehicle_cannon_launch_speed() const;
    void set_vehicle_cannon_pitch_lift(float lift_mps);
    [[nodiscard]] float vehicle_cannon_pitch_lift() const;

    // True when a 16-byte script guid is safe to pass to DOES_ENTITY_EXIST.
    // All-ones lanes are the unsettled-entity sentinel: 0x00437490 treats them
    // as a live key and 0x00437501 jumps to 0xFFFFFFFFFFFFFFFF.
    [[nodiscard]] static bool entity_guid_callable(vise::NativeHandle h) noexcept {
        if (h.lo == 0u && h.hi == 0u) {
            return false;
        }
        if (h.lo == ~0ull || h.hi == ~0ull) {
            return false;
        }
        const uint32_t lanes[4] = {
            static_cast<uint32_t>(h.lo),
            static_cast<uint32_t>(h.lo >> 32u),
            static_cast<uint32_t>(h.hi),
            static_cast<uint32_t>(h.hi >> 32u),
        };
        for (uint32_t lane : lanes) {
            if (lane == 0xFFFFFFFFu) {
                return false;
            }
        }
        return true;
    }

    // Carry / Telekinesis Hold & Throw (verified 1.0.2.1 entity physics).
    void carry_pickup_nearest_npc();
    void carry_pickup_nearest_vehicle();
    void carry_drop_gently();
    void carry_throw_forward();
    void set_carry_active(bool enabled);
    void set_carry_throw_speed(float speed_mps);
    void set_carry_hold_distance(float dist_m);
    [[nodiscard]] bool is_carrying_entity() const noexcept;
    [[nodiscard]] bool is_carrying_vehicle() const noexcept;
    [[nodiscard]] float carry_throw_speed() const noexcept;
    [[nodiscard]] float carry_hold_distance() const noexcept;

    // Vehicle Handling / Drift / Stance tuning helpers (thread-safe).
    void reset_vehicle_handling_to_stock();
    [[nodiscard]] VehicleHandlingTuning vehicle_handling_tuning() const;

private:
    // Owned here so implicit DLL detach never depends on global destruction order.
    std::unique_ptr<TrainerRuntimeExt> runtime_ext_;

    struct SelfState {
        bool god_mode = false;
        bool infinite_health = false;
        bool bulletproof = false;
        bool fireproof = false;
        bool explosionproof = false;
        bool meleeproof = false;
        bool no_critical_hits = false;
        bool no_ragdoll = false;
        bool invisible = false;
        bool low_gravity = false;
        bool super_jump = false;
        float fast_run_mult = 1.0f;
        bool infinite_stamina = false;
        bool infinite_focus = false;
        bool never_drown = false;
        bool infinite_breath = false;
        bool sprint_indoors = false;
        bool no_restricted_areas = false;
        bool noclip = false;
        float noclip_speed = 35.0f;
        bool animal_controls = false;
        int cash_bucket = 0; // 0 = Wallet (0x96F2DE61), 1 = Bank (0x545AA73A), 2 = Stash (0xA1768710)
        int cash_transfer_from = 1; // Transfer Money source bucket (same indices as cash_bucket)
        int cash_transfer_to = 0;   // Transfer Money destination bucket
        int64_t cash_transfer_amount = 0; // Typed Transfer Money amount (0 = not set)
    };

    // Self > Criminal Profile (story temperament). Menu picks plus the script thread's last read.
    struct CriminalProfileState {
        int character = 0;   // criminal_profile::kCharacterChoices index (0 = current protagonist)
        int target_tier = 0; // criminal_profile::Tier index
        bool lock = false;
        uint32_t lock_key = 0u;
        float lock_value = 0.0f;
        int32_t lock_condition = 0;
        bool have_read = false; // last read below is valid
        uint32_t key = 0u;
        float value = 0.0f;
        int32_t level = 0;
        int32_t condition = 0;
        bool verify_pending = false; // check the delta landed on the next refresh
        uint32_t verify_key = 0u;
        float verify_before = 0.0f;
        float verify_target = 0.0f;
        double refresh_timer = 0.0;
        double lock_timer = 0.0;
    };

    struct WantedState {
        bool never_wanted = false;
        bool crimes_no_stars = false;
        bool police_ignore = false;
        bool everyone_ignore = false;
        int wanted_level = 0;
        int max_wanted_level = 6;
        bool auto_suppress_witness_reports = false;
        int law_exemption_index = kDefaultLawExemptionIndex;
    };

    struct VehicleState {
        bool spawn_inside = true;
        bool unlock_on_spawn = true;
        bool delete_previous_spawn = true;
        bool spawn_upgraded = false;
        bool spawn_godmode = false;
        bool tag_spawned_vehicles_blip = false;

        bool god_mode = false;
        bool auto_repair = false;
        bool bulletproof_tyres = false;
        bool seatbelt = false;
        bool prevent_auto_shuffle = false;
        bool auto_clean = false;
        bool auto_flip = false;
        bool no_gravity = false;
        bool horn_boost = false;
        bool auto_drive = false;
        bool rainbow_paint = false;
        bool vehicle_invisible = false;
        bool infinite_nitrous = false;
        bool infinite_fuel = false;
        bool handbrake = false;
        bool burnout = false;
        bool hazards = false; // both indicators: Trainer::set_hazard_lights
        bool interior_light = false;
        bool siren_on = false;
        bool siren_muted = false;
        bool fullbeam = false;
        bool indicator_left = false;
        bool indicator_right = false;
        std::array<bool, scarlett::kVerifiedLightGroups.size()> light_group_overrides{};
        float interior_light_intensity = 1.0f;
        float dirt_level = 0.0f;          // Normalized [0.0f..1.0f]
        float interior_dirt_level = 0.0f; // Normalized [0.0f..1.0f]
        float mud_level = 0.0f;           // Normalized [0.0f..1.0f] via _SET_MUD_LEVEL_FOR_VEHICLE
        bool unbreakable_lights = false;  // SET_VEHICLE_HAS_UNBREAKABLE_LIGHTS
        bool wheels_can_break = true;     // SET_VEHICLE_WHEELS_CAN_BREAK
        std::string last_paint_preset_name;
        float engine_health = 1.0f;       // Normalized [0.0f..1.0f] (GlobalECS_G15: damage = 1.0f - health)
        int lights_mode = 2;              // Verified 1.0.2.1 SET_VEHICLE_LIGHTS: 1=Off, 2=On
        float boost_speed = 70.0f;
        float top_speed_mult = 1.0f;
        VehicleHandlingTuning handling{};
        StanceApplyResult last_stance_result = StanceApplyResult::NoChange;
        float last_estimated_top_speed_mps = -1.0f;
        bool engine_on = true;
        bool doors_locked = false;
        int speedometer_mode = 0; // 0 = Off, 1 = KM/H, 2 = MPH
    };

    struct WeaponState {
        bool infinite_ammo = false;   // WEAPON::_SET_PED_INFINITE_AMMO_ALL
        bool no_reload = false;       // WEAPON::_SET_PED_INFINITE_AMMO_CLIP
        bool explosive_ammo = false;  // PLAYER::_SET_EXPLOSIVE_AMMO_CHEAT (persistent bit 0)
        bool fire_ammo = false;       // PLAYER::_SET_FORCE_PLAYER_CHEAT_FLAG (persistent bit 1)
        bool one_hit_kill = false;    // PED::_SET_DAMAGE_MODIFIER_FOR_DAMAGE_TYPE(0..18, 100.0f)
        float damage_mult = 1.0f;     // Outgoing damage multiplier across damage types 0..18
        int longarm_carry_limit = 2;  // INVENTORY::_SET_LONGARM_CARRY_LIMIT [2..50], default 2
        bool teleport_gun = false;
        bool explosion_gun = false;
        bool airstrike_gun = false;
        bool delete_gun = false;
        bool vehicle_cannon = false;
        bool launch_gun = false;
        int vehicle_cannon_model_idx = 0;
        float vehicle_cannon_speed_mps = sandbox::kVehicleCannonLaunchSpeedMps;
        float vehicle_cannon_pitch_lift_mps = sandbox::kVehicleCannonUpArcMps;
        int explosion_type = kExplosionTagDefault; // Verified eExplosionTag range 0..67 (38 = Rocket)
        bool loadout_clear_existing = true;        // Clear existing carry slots before applying a Weapon Loadout preset
    };

    struct TeleportState {
        int forward_distance = 15;
        int up_distance = 50;
        bool has_undo = false;
        vise::Vec3 undo_pos{};
        float undo_heading = 0.0f;
    };

    struct WorldState {
        float wetness_override = 0.0f;
        float wind_speed = 0.0f;
        bool freeze_time = false;
        float time_scale = 1.0f;
        float clock_speed_mult = 1.0f;
        bool blackout = false;
        bool pausemap_zone_override = false;
        int beaufort_scale = -1; // -1 = Auto, 0 = Glassy Calm .. 12 = Hurricane
        float water_height_offset = 0.0f;
        float wave_height_scaler = 1.0f;
        bool show_bookmark_blips = false;
        bool reveal_map = false;
    };

    struct CarryState {
        bool active = false;
        bool is_vehicle = false;
        float throw_speed = kDefaultCarryThrowSpeed; // [15..80 m/s]
        float hold_distance = kDefaultCarryHoldDistance; // [3..15 m]
    };

    struct CarryRuntime {
        bool active = false;
        bool is_vehicle = false;
        bool has_pos = false;
        vise::NativeHandle entity{};
        vise::Vec3 hold_pos{};
    };

    struct BodyguardState {
        bool god_mode = false;
        int formation = 0; // 0=Loose, 1=Surround Inward, 2=Surround Ahead, 3=Line Abreast, 4=Follow In Line
    };

    struct TrackedBodyguard {
        vise::NativeHandle handle{};
        bool is_partner = false;
    };

    struct NearbyNpcInspectInfo {
        int32_t health = 0;
        int32_t max_health = 0;
    };

    struct TrackedBookmarkBlip {
        float x = 0.0f;
        float y = 0.0f;
        float z = 0.0f;
        int32_t blip = 0;
    };

    struct TrackedVehicleBlip {
        vise::NativeHandle vehicle{};
        int32_t blip = 0;
    };

    enum class BodyguardSpawnPhase {
        Idle,
        WaitingModel,
        WaitingSpawnTask,
    };

    struct AsyncBodyguardSpawn {
        BodyguardSpawnPhase phase = BodyguardSpawnPhase::Idle;
        uint64_t model_hash = 0u;
        std::string label;
        vise::Vec3 spawn_pos{};
        float spawn_heading = 0.0f;
        vise::NativeHandle source_outfit_ped{};
        scarlett::AsyncEntityTask spawn_task{};
        double elapsed_sec = 0.0;
        double poll_timer_sec = 0.0;
    };

    struct TrackedNpc {
        vise::NativeHandle handle{};
        std::string label;
    };

    enum class NpcSpawnPhase {
        Idle,
        WaitingModel,
        WaitingSpawnTask,
        Aborting,
    };

    struct AsyncNpcSpawn {
        NpcSpawnPhase phase = NpcSpawnPhase::Idle;
        uint64_t model_hash = 0u;
        std::string label;
        vise::Vec3 spawn_pos{};
        float spawn_heading = 0.0f;
        scarlett::AsyncEntityTask spawn_task{};
        std::string abort_message;
        double elapsed_sec = 0.0;
        double poll_timer_sec = 0.0;
    };

    struct CameraState {
        bool freecam = false;
        bool freeze_player = true;
        float speed = 30.0f;
        float speed_mult = 1.0f; // Photo Mode speed multiplier [0.25x..5.0x]
        float look_speed = 90.0f;
        float fov = 60.0f;
        float roll_deg = 0.0f;   // Camera roll tilt in degrees [-80..+80]
        float motion_blur = 0.0f;
        float shake_amplitude = 1.0f;
        bool first_person = false;
        int first_person_mode = 0; // 0 = Native (1.0.2.1 Engine), 1 = Scripted Eye Cam
        bool first_person_in_vehicles = false;
        float first_person_fov = 75.0f;
        float first_person_head_forward = 0.24f;
        float first_person_head_height = 0.06f;
    };

    struct VisualFxState {
        float timecycle_strength = 1.0f;
        bool night_vision = false;
        bool thermal_vision = false;
        bool suspend_postfx = false;
        std::array<bool, scarlett::kVerifiedPostFxPresets.size()> postfx_active{};
    };

    struct PopulationState {
        bool ghost_town = false;
        float traffic_density = 1.0f;      // [0.0f..3.0f]
        float parked_density = 1.0f;       // [0.0f..3.0f]
        float ped_density = 1.0f;          // [0.0f..3.0f] (unclamped via SET_PED_DENSITY_MULT_FRAME)
        float scenario_ped_density = 1.0f; // [0.0f..1.0f] (reduction-only vminss in 1.0.2.1)
        bool disable_road_pop = false;
        bool random_boats = true;
        bool random_trains = true;
        bool random_cops = true;
        int clear_area_radius_idx = 2; // 0=25m, 1=50m, 2=100m, 3=200m
        bool clear_spare_mission_entities = true;
        bool keep_area_clear = false;
    };

    struct MiscState {
        bool hide_hud = false;
        bool hide_minimap = false;
    };

    enum class SpawnPhase {
        Idle,
        WaitingModel,
        WaitingTaskResult,
        PostProcessing,
    };

    struct AsyncVehicleSpawn {
        std::optional<bool> addon_seat;
        SpawnPhase phase = SpawnPhase::Idle;
        std::string model_name;
        std::string display_name;
        uint64_t model_hash = 0;
        vise::Vec3 spawn_pos{};
        float spawn_heading = 0.0f;
        vise::NativeHandle owner_ped{};
        vise::NativeHandle result_vehicle{};
        double elapsed_sec = 0.0;
        VehicleSpawnTiming timing{};
        vise::NativeHandle previous_vehicle{};
        bool waiting_for_task_token = false;
        std::optional<VehiclePreset> preset_to_apply;
        uint32_t factory_preset = 0u;
        int modkit_wait_ticks = 0;
        std::optional<GarageRestore> garage;
    };

    struct AsyncWeaponAcquire {
        bool active = false;
        vise::NativeHandle owner_ped{};
        uint32_t weapon_key = 0u;
        std::string display_name;
        bool already_owned = false;
        bool quiet_toast = false;
        bool use_give_task = false;
        bool awaiting_give_submit = false;
        scarlett::AsyncEntityTask give_task{};
        double elapsed_sec = 0.0;
    };

    struct QueuedWeaponAcquire {
        uint32_t weapon_key = 0u;
        std::string display_name;
        uint32_t ammo_qty = 0u;
    };

    struct AsyncTeleport {
        bool active = false;
        float target_x = 0.0f;
        float target_y = 0.0f;
        float fallback_z = 200.0f;
        float target_heading = 0.0f;
        bool need_ground = true;
        bool moved = false;
        bool load_scene_started = false;
        bool load_scene_ready = false;
        bool froze_entity = false;
        int ready_samples = 0;
        double elapsed_sec = 0.0;
        double settle_sec = 0.0;
        vise::NativeHandle owner_ped{};
        vise::NativeHandle target_entity{};
        std::string label = "waypoint";
    };

    struct OriginalWeatherState {
        uint32_t prev_hash = 0u;
        uint32_t next_hash = 0u;
        float blend = 0.0f;
        uint8_t frozen = 0u;
    };

    struct NitrousRuntime {
        vise::NativeHandle vehicle{};
        uint32_t original_part = 0u;
        bool installing = false;
        bool active = false;
        double elapsed_sec = 0.0;
    };

    enum class ObjectSpawnPhase {
        Idle,
        WaitingModel,
        WaitingEntity,
    };

    struct AsyncObjectSpawn {
        ObjectSpawnPhase phase = ObjectSpawnPhase::Idle;
        uint64_t model_hash = 0u;
        std::string label;
        vise::Vec3 spawn_pos{};
        float spawn_heading = 0.0f;
        bool place_on_ground = true;
        bool spawn_frozen = true;
        bool dynamic = false;
        std::optional<vise::Vec3> rotation;
        bool collision = true;
        bool use_task_spawner = false;
        bool abort_notified = false;
        scarlett::AsyncEntityTask spawn_task{};
        double elapsed_sec = 0.0;
        double poll_timer_sec = 0.0;
    };

    enum class PedMorphPhase {
        Idle,
        WaitingModel,
        WaitingSpawnTask,
        WaitingPlayerSwap,
    };

    struct AsyncPedMorph {
        PedMorphPhase phase = PedMorphPhase::Idle;
        uint64_t model_hash = 0u;
        std::string label;
        vise::Vec3 target_pos{};
        float target_heading = 0.0f;
        vise::Vec3 spawn_pos{};
        float spawn_heading = 0.0f;
        vise::NativeHandle old_ped{};
        vise::NativeHandle new_ped{};
        vise::NativeHandle target_veh{};
        int32_t target_seat = -2;
        vise::NativeHandle source_outfit_ped{};
        bool copy_outfit = false;
        bool old_ped_settled = false;
        scarlett::AsyncEntityTask spawn_task{};
        double elapsed_sec = 0.0;
        double poll_timer_sec = 0.0;
    };

    enum class OutfitStripPhase {
        Idle,
        WaitingRequest,
    };

    struct PendingOutfitStrip {
        OutfitStripPhase phase = OutfitStripPhase::Idle;
        uint32_t collection = kInvalidOutfitCollection;
        vise::NativeHandle ped{};
        bool target_is_spawned_npc = false;
        std::string label;
        uint64_t request_lo = 0u;
        uint32_t request_hi = 0u;
        double elapsed_sec = 0.0;
    };

    struct PendingLiveDressCleanup {
        bool active = false;
        int wait_ticks = 0;
        vise::NativeHandle expected_ped{};
        uint32_t item_hash = 0u;
        std::vector<uint32_t> other_cats;
    };

    enum class ProtagBringPhase {
        Idle,
        PreSwapBring,
        PostSwapVerify,
    };

    struct PendingProtagBring {
        ProtagBringPhase phase = ProtagBringPhase::Idle;
        int wait_ticks = 0;
        int ticks_elapsed = 0;
        vise::NativeHandle target_ped{};
        uint32_t target_perschar_hash = 0u;
        vise::Vec3 target_pos{};
        float target_heading = 0.0f;
        bool captured_pre_swap = false;
        std::string target_name;
    };

    enum class WardrobeOpPhase {
        Idle,
        WaitingGiveSubmit,
        WaitingGiveTask,
        WaitingEquipAfterGive,
        WaitingPersCharDespawn,
        WaitingPersCharRespawn,
    };

    struct AsyncWardrobeOp {
        WardrobeOpPhase phase = WardrobeOpPhase::Idle;
        uint32_t item_hash = 0u;
        std::string label;
        bool equip_on = true;
        bool is_male = true;
        scarlett::AsyncEntityTask give_task{};
        vise::NativeHandle perschar{};
        vise::NativeHandle respawned_ped{};
        vise::Vec3 saved_pos{};
        float saved_heading = 0.0f;
        vise::NativeHandle saved_veh{};
        int32_t saved_seat = -2;
        int wait_ticks = 0;
        double elapsed_sec = 0.0;
    };

    enum class CannonVehiclePhase {
        Idle,
        WaitingModel,
        WaitingTask,
        WaitingSettle,
    };

    // The async task holder is cannon_spawn_task_, not a field here.
    // `pending = {}` would drop a pinned holder without unpinning it.
    struct AsyncCannonVehicle {
        CannonVehiclePhase phase = CannonVehiclePhase::Idle;
        uint64_t model_hash = 0u;
        vise::Vec3 spawn_pos{};
        vise::Vec3 launch_dir{};
        float spawn_heading = 0.0f;
        vise::NativeHandle vehicle{};
        bool made_room = false;
        double elapsed_sec = 0.0;
        double retry_sec = 0.0;
    };

    struct QueuedCannonShot {
        bool valid = false;
        uint64_t model_hash = 0u;
        VehicleCannonLaunch pose{};
    };

    struct CannonImpulse {
        vise::NativeHandle veh{};
        vise::Vec3 velocity{};
        int ticks_left = 0;
    };

    // Internal helpers (thread-safe enqueue + logging/toast).
    void enqueue(std::function<void()> fn);
    void invoke_extension_item(vise_menu_ext_handle_t handle, std::string label,
                               std::optional<bool> enabled = std::nullopt);
    void log(vise_log_level_t level, const std::string& msg) const;
    void notify(std::string msg);

    // Script-thread helpers.
    [[nodiscard]] vise::NativeHandle get_player_ped() const noexcept;
    [[nodiscard]] vise::NativeHandle get_player_vehicle(vise::NativeHandle ped) const noexcept;
    [[nodiscard]] vise::NativeHandle get_move_target(vise::NativeHandle ped) const noexcept;

    void apply_self_tick(vise::NativeHandle ped, double dt);
    void apply_animal_controls_tick(vise::NativeHandle ped, bool in_vehicle, bool noclip, bool freecam);
    void add_animal_control_rows(MenuPage& page);
    void refresh_animal_classification(vise::NativeHandle ped);
    void poll_quick_hotkeys();
    void poll_quick_hotkeys_with_state(bool foreground,
                                       bool suppressed,
                                       bool noclip_down,
                                       bool freecam_down,
                                       bool waypoint_down,
                                       bool heal_down,
                                       bool firstperson_down = false);
    void apply_noclip_tick(vise::NativeHandle ped, double dt);
    void stop_noclip_unconditionally(vise::NativeHandle target, vise::NativeHandle ped);
    void apply_camera_tick(vise::NativeHandle ped, double dt);
    void stop_freecam_unconditionally(vise::NativeHandle ped);
    void apply_first_person_tick(vise::NativeHandle ped, double dt);
    void stop_first_person_unconditionally(bool is_shutdown = false);
    void apply_population_tick(double dt);
    void apply_chaos_tick(vise::NativeHandle ped, double dt);
    void restore_world_chaos();
    void chaos_restore_wanted(vise::NativeHandle ped);
    void chaos_restore_cop(vise::NativeHandle ped);
    void chaos_restore_dispatch(vise::NativeHandle ped);
    void chaos_restore_drivers();
    void chaos_restore_weapons();
    void chaos_restore_arm();
    void chaos_restore_ambush();
    void chaos_restore_longarm(vise::NativeHandle ped);
    void chaos_apply_cop(vise::NativeHandle ped, int scale);
    void chaos_apply_dispatch(vise::NativeHandle ped, int rate);
    void chaos_apply_longarm(vise::NativeHandle ped, bool enabled);
    void chaos_sweep_drivers(vise::NativeHandle ped, const chaos_logic::Config& cfg);
    void chaos_sweep_weapons(vise::NativeHandle ped);
    void chaos_sweep_arm(vise::NativeHandle ped);
    void chaos_sweep_ambush(vise::NativeHandle ped, int rate);
    void chaos_calm_driver(const chaos_logic::TouchSlot& slot);
    void chaos_apply_ped_weapon_flags(vise::NativeHandle ambient);
    void chaos_restore_ped_weapon_drop_flags(vise::NativeHandle ambient);
    [[nodiscard]] bool chaos_top_up_ped_weapon(vise::NativeHandle ambient,
                                               uint32_t weapon_key,
                                               int fallback_ammo,
                                               chaos_logic::TouchSlot& slot);
    void chaos_drain_pending_ammo();
    void chaos_retire_gives() noexcept;
    ClearAreaResult clear_area_entities(ClearAreaMode mode, float radius, bool silent = false);
    void apply_world_tick(double dt);
    void apply_wanted_tick(vise::NativeHandle ped);
    void run_heat_wipe_step(HeatWipeStep step, vise::NativeHandle ped);
    void apply_criminal_profile_tick(vise::NativeHandle ped, double dt);
    [[nodiscard]] uint32_t resolve_criminal_profile_key(vise::NativeHandle ped, int character) const noexcept;
    [[nodiscard]] bool read_criminal_profile(uint32_t key, float& value, int32_t& level, int32_t& condition) const noexcept;
    void run_criminal_profile_plan(uint32_t key, float current_value, const criminal_profile::ApplyPlan& plan);
    [[nodiscard]] bool apply_paint_preset(vise::NativeHandle vehicle, const scarlett::VehiclePaintPreset& preset);
    void apply_vehicle_tick(vise::NativeHandle ped, double dt);
    void set_hazard_lights(bool on);
    void apply_weapon_tick(vise::NativeHandle ped, double dt);
    void apply_carry_tick(vise::NativeHandle ped, double dt);
    [[nodiscard]] bool is_carry_protected_entity(vise::NativeHandle ent,
                                                 vise::NativeHandle player_ped,
                                                 vise::NativeHandle player_veh) const noexcept;
    bool pickup_nearest_carry_entity(vise::NativeHandle ped, bool want_vehicle);
    void release_carried_entity(vise::NativeHandle ped, bool throw_forward, bool is_shutdown = false);
    void apply_bodyguards_tick(vise::NativeHandle ped);
    void apply_blips_tick();
    void advance_anim_player_tick(vise::NativeHandle ped, double dt);
    void advance_mission_replay_tick(double dt);
    void sample_core_stats_tick(vise::NativeHandle ped, double dt);
    void apply_training_levels_tick(vise::NativeHandle ped, double dt);
    void shutdown_training_levels();
    void apply_sandbox_toys_tick(vise::NativeHandle ped, double dt);
    void shutdown_sandbox_toys();
    [[nodiscard]] bool is_tracked_bodyguard(vise::NativeHandle h) const noexcept;
    void request_custom_anim_playback(const std::string& dict_input, const std::string& clip_input);
    void subscribe_custom_anim_events();
    void unsubscribe_custom_anim_events();
    static void VISE_CALL on_vfs_anim_event(void* user, vise_str_view_t name, vise_str_view_t payload);
    void handle_vfs_anim_event(std::string_view name, std::string_view payload);
    // Opt-in native pause menu "Quit Game" row (Menu Settings > Pause Menu).
    void sync_pause_quit_entry();
    void release_pause_quit_entry();
    static std::int32_t VISE_CALL on_pause_quit_select(void* user, vise_handle_t entry);
    [[nodiscard]] std::int32_t handle_pause_quit_select();
    void quit_game_now();
    void request_mission_stage_launch(std::size_t mission_idx, bool launch_when_ready);
    void sync_bookmark_blips();
    void clear_all_bookmark_blips();
    void attach_spawned_vehicle_blip(vise::NativeHandle veh);
    void remove_spawned_vehicle_blip(vise::NativeHandle veh);
    void clear_all_spawned_vehicle_blips();
    void prune_invalid_bodyguards();
    void configure_bodyguard(vise::NativeHandle player_ped, vise::NativeHandle guard_ped);
    void advance_bodyguard_spawn(vise::NativeHandle ped, double dt);
    void cancel_spawned_npc_animation(vise::NativeHandle target, bool stop_animation);
    void erase_tracked_spawned_npc(vise::NativeHandle target);
    [[nodiscard]] std::optional<TrackedNpc> find_tracked_spawned_npc(
        std::size_t idx, vise::NativeHandle expected_handle) const;
    [[nodiscard]] bool is_protected_npc_ped(vise::NativeHandle target, std::string& reason_out) const;
    void delete_spawned_npc(std::size_t idx, vise::NativeHandle target_handle);
    void delete_all_spawned_npcs();
    void remove_spawned_npc_wardrobe_tag(std::size_t idx, vise::NativeHandle target_handle,
                                         uint32_t tag_hash, const std::string& label = {});
    void stop_spawned_npc_animation(std::size_t idx, vise::NativeHandle target_handle);
    void play_curated_anim_on_spawned_npc(std::size_t idx, vise::NativeHandle target_handle,
                                          const anims::CuratedAnimPreset& preset);
    void request_spawned_npc_anim_playback(std::size_t idx, vise::NativeHandle target_handle,
                                           const std::string& dict_input,
                                           const std::string& clip_input);
    void advance_npc_spawn(vise::NativeHandle ped, double dt);
    void advance_spawned_npc_anim_tick(double dt);
    [[nodiscard]] std::vector<TrackedNpc> spawned_npcs_snapshot() const;
    void advance_vehicle_spawn(vise::NativeHandle ped, double dt);
    void advance_tracker_strip_jobs(double dt);
    void advance_weapon_acquire(vise::NativeHandle ped, double dt);
    [[nodiscard]] bool release_pending_weapon();
    void park_live_async_tasks() noexcept;
    void defer_outfit_collection_release(uint32_t handle);
    void poll_deferred_outfit_collections(double dt);
    void flush_deferred_outfit_collections();
    void advance_teleport(vise::NativeHandle ped, double dt);
    void advance_object_spawn(vise::NativeHandle ped, double dt);
    void load_vehicle_and_prop_stores();
    void advance_prop_set_playback(vise::NativeHandle ped, double dt);
    void finish_prop_set_spawn(bool spawned);
    void clear_prop_set_playback();
    void save_current_prop_set(const std::string& name);
    void start_prop_set(const std::string& name, bool relative);
    void clear_loaded_props();
    void delete_spawned_object(const SpawnedObjectEntry& entry);
    void save_current_garage_vehicle(const std::string& name, bool overwrite);
    bool capture_garage_vehicle(GarageVehicle& saved);
    void spawn_garage_copy(GarageVehicle saved, bool beside);
    void start_garage_spawn(const std::string& name);
    bool advance_garage_restore(vise::NativeHandle vehicle, double elapsed);
    void discard_unfinished_garage_spawn();
    void select_garage_handling(vise::NativeHandle vehicle);
    void reset_garage_handling();
    GarageHandling* garage_handling_for(vise::NativeHandle vehicle);
    VehicleStanceController& stance_controller_for(vise::NativeHandle vehicle, VehicleStanceController& fallback);
    void advance_ped_morph(vise::NativeHandle ped, double dt);
    void advance_wardrobe_op(vise::NativeHandle ped, double dt);
    void advance_outfit_strip(vise::NativeHandle ped, double dt);
    void release_pending_outfit_strip();
    void advance_live_dress_cleanup(vise::NativeHandle ped);
    void advance_random_outfit();
    bool execute_protagonist_swap(vise::NativeHandle target_ped,
                                  uint32_t target_perschar_hash,
                                  const std::string& target_name,
                                  bool captured_pre_swap,
                                  const vise::Vec3& pre_swap_pos,
                                  float pre_swap_hdg,
                                  bool arm_post_verify);
    void advance_protag_bring(vise::NativeHandle ped);
    void sync_cannon_preloaded_model(bool cannon_enabled, int model_idx);
    void advance_cannon_vehicle(vise::NativeHandle ped, double dt);
    void prune_invalid_spawned_objects();
    void sync_spawned_objects_cache();
    void sync_player_wardrobe_cache(const scarlett::PlayerWardrobeState& state);
    [[nodiscard]] int32_t find_ped_vehicle_seat(vise::NativeHandle ped, vise::NativeHandle veh) const noexcept;
    void begin_wardrobe_perschar_rebuild(vise::NativeHandle ped, bool is_male, const std::string& label);
    bool restore_original_protagonist_internal(bool quiet_if_not_morphed);
    bool copy_outfit_between_peds(vise::NativeHandle src_ped, vise::NativeHandle dst_ped) noexcept;
    void begin_ped_morph_internal(uint64_t hash64, const std::string& label,
                                  vise::NativeHandle source_outfit_ped, bool copy_outfit);
    void update_hud_snapshot(vise::NativeHandle ped);

    void begin_vehicle_spawn(const std::string& model_name, const std::string& display_name,
                             std::optional<VehiclePreset> preset = std::nullopt,
                             uint32_t factory_preset = 0u);
    void begin_vehicle_spawn_by_hash(uint64_t model_hash, const std::string& model_name,
                                     const std::string& display_name,
                                     std::optional<VehiclePreset> preset = std::nullopt,
                                     bool spawn_beside = false, uint32_t factory_preset = 0u,
                                     std::optional<bool> addon_seat = std::nullopt);
    void apply_vehicle_preset_to_current(uint32_t preset_hash, const std::string& label);
    void begin_weapon_acquire(vise::NativeHandle ped, uint32_t weapon_key,
                              const std::string& display_name, uint32_t ammo_qty);
    void begin_weapon_kit(vise::NativeHandle ped, std::size_t kit_index);
    void begin_weapon_loadout_preset(vise::NativeHandle ped, std::size_t preset_index);
    void save_current_weapon_loadout(vise::NativeHandle ped);
    void apply_saved_weapon_loadout(vise::NativeHandle ped);
    void advance_weapon_kit_queue(vise::NativeHandle ped);
    void refill_all_weapon_ammo(vise::NativeHandle ped);
    void apply_atmosphere_preset(std::size_t preset_index);
    void reset_atmosphere_to_live();
    void begin_waypoint_teleport(vise::NativeHandle ped);
    void teleport_to_nearest_road(vise::NativeHandle ped);
    void begin_ground_sweep_teleport(vise::NativeHandle ped, float x, float y,
                                     const std::string& label, float fallback_z = 200.0f,
                                     bool need_ground = true,
                                     std::optional<float> target_heading = std::nullopt);
    void save_current_position_bookmark(vise::NativeHandle ped);
    void save_current_spot_location(vise::NativeHandle ped);
    [[nodiscard]] std::string format_telemetry_snapshot_line() const;
    void teleport_entity_safe(vise::NativeHandle ped, vise::Vec3 pos, float heading, bool save_undo);
    bool raycast_from_camera(vise::NativeHandle ignore_ent, float max_dist, vise::Vec3& out_hit) const;
    bool raycast_from_camera_ex(vise::NativeHandle ignore_ent, float max_dist,
                                vise::Vec3& out_hit, vise::NativeHandle& out_entity,
                                vise::Vec3* out_forward = nullptr) const;
    void try_swap_protagonist_path_a(uint32_t target_perschar_hash);
    void refresh_relationship_snapshot();

    // Menu page builders.
    MenuPage build_main_page();
    MenuPage build_self_page();
    MenuPage build_protagonist_page();
    MenuPage build_criminal_profile_page();
    MenuPage build_self_relationship_page();
    MenuPage build_bodyguards_page();
    MenuPage build_bodyguard_spawn_hub_page();
    MenuPage build_bodyguard_spawn_quick_picks_page();
    MenuPage build_bodyguard_spawn_all_page();
    MenuPage build_bodyguard_spawn_category_page(std::size_t category_idx);
    MenuPage build_wanted_page();
    MenuPage build_wanted_record_page();
    MenuPage build_vehicle_page();
    MenuPage build_vehicle_mods_page();
    MenuPage build_vehicle_extras_page();
    MenuPage build_vehicle_handling_page();
    MenuPage build_garage_page(const std::string& menu_id);
    MenuPage build_prop_sets_page(const std::string& menu_id);
    void ensure_installed_addons_loaded();
    void reload_installed_addons();
    MenuPage build_vehicle_spawner_page();
    MenuPage build_vehicle_versions_page(const std::string& id);
    MenuPage build_vehicle_standout_variants_page();
    MenuPage build_vehicle_live_presets_page();
    MenuPage build_vehicle_favorites_page();
    MenuPage build_vehicle_recent_page();
    MenuPage build_vehicle_search_page();
    MenuPage build_vehicle_presets_page();
    MenuPage build_vehicle_category_page(const std::string& category_id);
    MenuPage build_vehicle_spawn_opts_page();
    MenuRow make_vehicle_spawn_row(const std::string& model, const std::string& display,
                                   bool is_fav, uint32_t factory_preset = 0u);
    MenuPage build_weapon_page();
    MenuPage build_weapon_loadouts_page();
    MenuPage build_weapon_give_page();
    MenuPage build_weapon_category_page(const std::string& category_id);
    MenuPage build_teleport_page();
    MenuPage build_teleport_presets_page();
    MenuPage build_teleport_pois_page();
    MenuPage build_teleport_pois_all_page();
    MenuPage build_teleport_poi_category_page(const std::string& category_id);
    MenuPage build_self_scenarios_page();
    MenuPage build_self_scenarios_all_page();
    MenuPage build_self_scenario_category_page(const std::string& category_id);
    MenuPage build_self_animations_page();
    MenuPage build_self_anim_custom_page();
    MenuPage build_self_anim_zcd_page(const std::string& menu_id);
    void append_streamed_pack_controls(MenuPage& page);
    MenuPage build_self_anim_favorites_page();
    MenuPage build_self_anim_all_page();
    MenuPage build_self_anim_category_page(const std::string& category_id);
    MenuPage build_spawned_npc_anim_page(std::size_t idx);
    MenuPage build_spawned_npc_anim_favorites_page(std::size_t idx);
    MenuPage build_spawned_npc_anim_all_page(std::size_t idx);
    MenuPage build_spawned_npc_anim_category_page(std::size_t idx, const std::string& category_id);
    MenuPage build_spawned_npc_anim_custom_page(std::size_t idx);
    MenuPage build_spawned_npc_anim_zcd_page(std::size_t idx, const std::string& menu_id);
    MenuPage build_self_core_stats_page();
    MenuPage build_training_page(const std::string& menu_id);
    MenuPage build_sandbox_page(const std::string& menu_id);
    MenuPage build_world_missions_page();
    void add_story_flow_catalog_rows(MenuPage& page);
    [[nodiscard]] bool try_build_story_flow_page(const std::string& menu_id, MenuPage& out);
    MenuPage build_story_flow_page(int chapter);
    MenuPage build_story_flow_detail(std::size_t index);
    MenuPage build_story_flow_active_page();
    MenuPage build_story_flow_active_node_detail(uint32_t node);
    void refresh_story_flow_active_snapshot(bool force_core_refresh);
    void notify_story_flow_refreshed();
    void request_pass_active_story_node(uint32_t node, const std::string& label);
    void advance_story_flow_status();
    [[nodiscard]] bool story_flow_pending() const;
    void add_save_protection_rows(MenuPage& page);
    void advance_save_protection(vise::NativeHandle ped, double dt_sec);
    [[nodiscard]] bool model_change_blocked_by_save() const;
    MenuPage build_world_missions_list_page(bool verified_only);
    MenuPage build_mission_detail_page(std::size_t mission_idx);
    MenuPage build_saved_locations_page();
    MenuPage build_saved_positions_page();
    MenuPage build_saved_bookmarks_delete_page();
    MenuPage build_camera_page();
    MenuPage build_camera_freecam_page();
    MenuPage build_world_page();
    MenuPage build_world_carry_page();
    MenuPage build_world_zones_page();
    MenuPage build_world_audio_page();
    MenuPage build_weather_page();
    MenuPage build_water_page();
    MenuPage build_world_fx_page();
    MenuPage build_world_pop_page();
    MenuPage build_world_chaos_page();
    MenuPage build_time_page();
    MenuPage build_luau_scripts_page();
    MenuPage build_luau_examples_page();
    MenuPage build_extensions_page();
    MenuPage build_extension_submenu_page(const std::string& page_id);
    MenuRow make_extension_row(const ExtItemSnapshot& item, std::string description);
    MenuPage build_misc_page();
    MenuPage build_live_diagnostics_page();
    MenuPage build_loadouts_page();
    MenuPage build_loadouts_delete_page();
    MenuPage build_settings_page();
    MenuPage build_settings_diagnostics_page();
    MenuPage build_settings_perf_page();
    MenuPage build_settings_key_bindings_page();
    // One flag per binding: does its row still exist (and is it bindable)?
    [[nodiscard]] std::vector<bool> row_bindings_availability(const std::vector<RowKeyBinding>& items);
    void on_row_key_bindings_changed();
    MenuPage build_object_spawner_page();
    MenuPage build_object_verified_page();
    MenuPage build_prop_catalog_page(const std::string& id);
    MenuPage build_object_live_page();
    MenuPage build_object_manage_page();
    MenuPage build_object_inspector_page(std::size_t idx);
    MenuPage build_wardrobe_models_hub_page();
    MenuPage build_npc_spawner_page();
    MenuPage build_npc_spawn_quick_picks_page();
    MenuPage build_npc_spawn_all_page();
    MenuPage build_npc_spawn_categories_page();
    MenuPage build_npc_spawn_category_page(std::size_t category_idx);
    MenuPage build_spawned_npcs_page();
    MenuPage build_spawned_npc_page(std::size_t idx);
    MenuPage build_spawned_npc_outfit_page(std::size_t idx);
    MenuPage build_model_changer_page();
    MenuPage build_model_quick_picks_page();
    MenuPage build_model_all_page();
    MenuPage build_model_category_page(std::size_t category_idx);
    MenuPage build_model_nearby_page();
    MenuPage build_model_nearby_action_page(std::size_t idx);
    MenuPage build_model_verified_page();
    MenuPage build_model_live_page();
    MenuPage build_wardrobe_customizer_page();
    MenuPage build_wardrobe_clothing_categories_page();
    MenuPage build_wardrobe_hair_body_categories_page();
    MenuPage build_wardrobe_category_page(std::size_t category_idx);
    MenuPage build_wardrobe_all_page();
    MenuPage build_wardrobe_catalog_page();
    MenuPage build_wardrobe_strip_page();

    void apply_loadout_preset(const LoadoutPreset& preset);

    // Profile persistence helpers (capture_profile_locked requires state_mutex_).
    [[nodiscard]] MenuProfileData capture_profile_locked() const;
    void maybe_auto_save_profile();
    void maybe_auto_save_toggles();

    // Cached snapshot helper for Luau script discovery.
    LuauScriptSnapshot luau_snapshot(bool force_refresh = false);

    // Persistence path helpers.
    static std::filesystem::path config_dir();
    static std::filesystem::path settings_path();
    static std::filesystem::path locations_path();
    std::filesystem::path resolved_saved_locations_path() const;
    static std::filesystem::path favorites_path();
    std::filesystem::path resolved_favorites_path() const;
    std::filesystem::path resolved_loadouts_path() const;
    static std::filesystem::path crash_guard_path();
    void clear_crash_guard();

    // Host / native invoker.
    const vise_host_api_v1* host_ = nullptr;
    natives::Invoker inv_{};

    // Callbacks (guarded by sink_mutex_).
    mutable std::mutex sink_mutex_;
    std::function<void(std::string)> toast_sink_;
    std::function<void(const MenuSettings&)> settings_sink_;

    // Script action queue.
    std::mutex queue_mutex_;
    std::deque<std::function<void()>> action_queue_;

    // Serializes disk writes (profile, saved locations, favorites, loadouts).
    mutable std::mutex io_mutex_;

    // Shared trainer configuration/state (guarded by state_mutex_).
    mutable std::mutex state_mutex_;
    SelfState self_{};
    WantedState wanted_{};
    CriminalProfileState criminal_{};
    VehicleState vehicle_{};
    WeaponState weapon_{};
    TeleportState teleport_{};
    WorldState world_{};
    CarryState carry_{};
    CameraState camera_{};
    VisualFxState fx_{};
    PopulationState pop_{};
    chaos_logic::Config chaos_{};
    BodyguardState bodyguard_cfg_{};
    MiscState misc_{};
    scarlett::GamePause game_pause_;
    MenuSettings settings_{};
    // -1 until Settings reads vise.ini. 0 off, 1 on.
    mutable std::atomic<int> update_reminder_cache_{-1};
    QuickHotkeyBindings quick_hotkeys_{};
    RowKeyBindingSet row_bindings_{};
    std::vector<StartupToggle> startup_toggles_;
    std::atomic<std::uint64_t> row_bindings_rev_{1u};
    // Whether each bound row still exists. Each answer is refreshed after a few
    // seconds, at most one stale page per Key Bindings page build, so an open
    // Key Bindings page never rebuilds every bound page in one frame.
    std::mutex row_binding_avail_mutex_;
    RowAvailabilityCache row_binding_avail_;
    std::chrono::steady_clock::time_point row_bindings_clear_armed_until_{};
    MenuSettingsStore settings_store_{};
    bool auto_save_enabled_ = false;
    bool save_toggles_enabled_ = true;
    ObjectSpawnOptions object_spawn_opts_{};
    WardrobeGroomingState wardrobe_state_{};
    std::vector<SpawnedObjectEntry> spawned_objects_cache_;
    std::vector<LiveModelEntry> live_object_models_cache_;
    std::vector<LiveModelEntry> live_ped_models_cache_;
    std::vector<NearbyPedEntry> nearby_npcs_cache_;
    std::vector<NearbyNpcInspectInfo> nearby_npcs_inspect_cache_;
    std::vector<LiveOutfitPresetEntry> live_outfit_presets_cache_;
    std::vector<LiveWardrobeItemEntry> live_wardrobe_items_cache_;
    bool live_objects_auto_loaded_ = false;
    bool live_objects_scan_in_flight_ = false;
    bool ped_show_all_models_ = false;
    std::array<bool, ped_catalog::kPedCategories.size()> ped_cat_validated_{};
    std::array<uint8_t, ped_catalog::kPedCatalog.size()> ped_model_valid_cache_{};
    bool wardrobe_show_all_genders_ = false;
    bool wardrobe_inventory_loaded_ = false;
    bool wardrobe_is_male_ = true;
    std::unordered_map<uint32_t, bool> wardrobe_owned_map_;
    uint32_t wardrobe_random_lock_mask_ = 0u;
    int wardrobe_random_slot_choice_ = 0;
    uint64_t cached_player_model_hash_ = 0u;
    VehicleFavoritesStore favorites_{};
    std::filesystem::path favorites_path_override_;
    SavedLocationStore saved_locations_{};
    std::filesystem::path saved_locations_path_override_;
    LoadoutPresetStore loadouts_{};
    GarageStore garage_{};
    PropSetStore prop_sets_{};
    std::filesystem::path loadouts_path_override_;
    std::vector<uint32_t> saved_weapon_loadout_;
    uint32_t saved_weapon_loadout_active_ = 0u;
    bool has_pre_swap_spot_ = false;
    vise::Vec3 last_pre_swap_pos_{};
    float last_pre_swap_hdg_ = 0.0f;
    VehicleSearchFilter vehicle_search_{};
    // Vehicle Forge index. Read on the overlay thread; Refresh reloads it.
    std::vector<forge_index::AddonPackage> installed_addons_;
    bool installed_addons_loaded_ = false;
    std::vector<scarlett::LiveVehiclePreset> live_vehicle_presets_cache_;
    bool live_vehicle_presets_scanned_ = false;
    bool live_vehicle_presets_unlisted_only_ = true;
    std::string live_vehicle_presets_scope_model_;
    std::string live_vehicle_presets_scope_display_;
    // Script thread only. Never infer a preset from a model shared by multiple cars.
    struct SpawnVersion { vise::NativeHandle handle; uint64_t model; uint32_t preset; };
    std::vector<SpawnVersion> spawn_versions_;
    std::string last_spawned_model_;
    std::vector<uint32_t> cached_weather_hashes_;
    uint32_t cached_protagonist_hash_ = 0u;
    int32_t relationship_target_ = relationship::kDefaultTarget;
    relationship::Snapshot relationship_snap_{};
    std::chrono::steady_clock::time_point relationship_lock_confirm_until_{};
    uint32_t cached_radio_station_hash_ = 0u;
    int cached_radio_station_cursor_ = 0;
    LuauScriptManager luau_mgr_{};
    LuauScriptSnapshot luau_snapshot_{};
    bool luau_snapshot_loaded_ = false;
    std::chrono::steady_clock::time_point luau_last_scan_{};

    // Animation Player, Mission Replay / Stage Launcher, and Protagonist Core Stats state (guarded by state_mutex_).
    anims::AnimPlaybackOptions anim_opts_{};
    anims::AnimFavorites anim_favorites_{};
    std::string anim_custom_dict_input_;
    std::string anim_custom_clip_input_;
    std::string anim_last_played_label_;
    stats::CoreStatsState core_stats_{};
    stats::CoreStatsSnapshot core_stats_snap_{};
    training::TrainingState training_state_{};
    sandbox::SandboxConfig sandbox_cfg_{};
    bool mission_allow_risky_ = false;
    missions::StageSelectionMode mission_stage_mode_ = missions::StageSelectionMode::Stage1;
    uint32_t mission_custom_stage_hash_ = 0u;
    std::string mission_custom_stage_label_;
    bool mission_flag_live_ = false;
    bool mission_flag_readable_ = false;
    double mission_teardown_cooldown_sec_ = 0.0;
    std::vector<missions::ActiveMissionThread> active_mission_threads_cache_;
    missions::ScriptProgramInfo last_inspected_mission_prog_{};
    bool story_flow_available_ = false;
    bool story_flow_running_live_ = false;
    std::vector<uint32_t> active_story_nodes_cache_;
    uint32_t story_pass_confirm_node_ = 0u;
    std::chrono::steady_clock::time_point story_pass_confirm_until_{};

    // Thread-safe HUD & live diagnostics snapshots.
    mutable std::mutex hud_mutex_;
    HudState hud_{};
    LiveDiagnosticsSnapshot diag_{};
    GamepadKind active_gamepad_kind_ = GamepadKind::None;
    GamepadBackend active_gamepad_backend_ = GamepadBackend::None;
    std::string active_gamepad_name_{};
    NativeGamepadPoller freecam_sdl3_pad_{};
    GamepadBackend freecam_last_pad_backend_ = GamepadBackend::None;

    // Script-thread-only runtime state.
    bool logged_first_live_tick_ = false;
    bool prev_invisible_ = false;
    bool prev_low_gravity_ = false;
    bool prev_noclip_ = false;
    bool prev_god_mode_ = false;
    bool prev_no_critical_hits_ = false;
    bool prev_no_ragdoll_ = false;
    bool prev_inf_stamina_ = false;
    bool prev_never_drown_ = false;
    bool prev_inf_ammo_ = false;
    bool prev_no_reload_ = false;
    bool prev_explosive_ammo_ = false;
    bool prev_fire_ammo_ = false;
    bool prev_damage_mod_ = false;
    bool longarm_limit_modified_ = false;
    bool prev_never_wanted_ = false;
    bool prev_crimes_no_stars_ = false;
    bool prev_police_ignore_ = false;
    bool prev_everyone_ignore_ = false;
    bool prev_suppress_witness_reports_ = false;
    bool prev_veh_god_ = false;
    bool prev_veh_no_grav_ = false;
    bool prev_veh_burnout_ = false;
    bool prev_veh_inf_fuel_ = false;
    bool prev_veh_invisible_ = false;
    bool prev_seatbelt_ = false;
    bool prev_prevent_auto_shuffle_ = false;
    bool prev_space_down_ = false;
    bool prev_animal_space_ = false;
    bool prev_animal_land_ = false;
    bool prev_animal_attack_ = false;
    bool animal_latched_ = false;
    bool animal_task_held_ = false;
    bool animal_bite_valid_ = false;
    std::atomic<bool> animal_attack_pulse_{false};
    animal_controls::Session animal_session_{};
    animal_controls::Classification animal_cls_{};
    animal_controls::Vec3 animal_bite_from_{};
    vise::NativeHandle animal_ped_{};
    vise::NativeHandle animal_target_{};
    uint64_t animal_model_hash_ = 0u;
    uint64_t animal_named_hash_ = 0u;
    std::string animal_model_name_;
    bool prev_hk_noclip_down_ = false;
    bool prev_hk_freecam_down_ = false;
    bool prev_hk_waypoint_down_ = false;
    bool prev_hk_heal_down_ = false;
    bool prev_hk_firstperson_down_ = false;
    uint32_t last_proofs_mask_ = 0u;
    float last_fast_run_mult_ = 1.0f;
    std::atomic<bool> fast_run_reset_pending_{true};
    double focus_refresh_timer_ = 0.0;
    fast_run::FastRunEngine fast_run_engine_{};
    float last_veh_density_cap_ = 1.0f;
    std::optional<int32_t> orig_ms_per_game_minute_;
    std::optional<OriginalWeatherState> orig_weather_;

    double super_jump_cooldown_ = 0.0;
    float prev_ped_vel_z_ = 0.0f;
    double special_ammo_cooldown_ = 0.0;
    // Vehicle Cannon only. Other fun guns keep special_ammo_cooldown_.
    double cannon_shot_cooldown_sec_ = 0.0;
    double veh_repair_timer_ = 0.0;
    double veh_flip_timer_ = 0.0;
    double veh_burnout_timer_ = 0.0;
    double veh_rainbow_timer_ = 0.0;
    std::size_t veh_rainbow_index_ = 0u;
    std::vector<scarlett::PaintModItem> cached_paint_catalog_;
    std::vector<scarlett::PaintModItem> vehicle_paint_catalog_;
    vise::NativeHandle paint_catalog_vehicle_{};
    double next_paint_catalog_scan_ = 0.0;
    double next_vehicle_paint_scan_ = 0.0;
    double breath_timer_ = 0.0;
    double time_scale_timer_ = 0.0;
    double hud_clock_timer_ = 15.0;
    double ext_json_sync_timer_ = 0.0;
    std::atomic<PluginMenuRegistry*> ext_registry_{nullptr};
    std::atomic<bool> control_pipe_active_{false};
    mutable std::mutex control_pipe_status_mutex_;
    std::string control_pipe_error_;

    vise::NativeHandle noclip_target_{};
    vise::Vec3 noclip_pos_{};
    vise::Vec3 noclip_last_set_pos_{};
    bool noclip_has_pos_ = false;
    bool noclip_force_release_ = false;
    int noclip_release_ticks_ = 0;
    bool noclip_lock_has_tid_ = false;
    int32_t noclip_lock_thread_id_ = 0;
    vise::NativeHandle noclip_locked_ent_{};
    bool noclip_locked_is_ped_ = false;
    double noclip_unlock_elapsed_sec_ = 0.0;
    vise::NativeHandle noclip_land_ent_{};
    vise::NativeHandle noclip_land_ped_{};
    double noclip_land_grace_sec_ = 0.0;

    int32_t freecam_handle_ = -1;
    vise::Vec3 freecam_pos_{};
    vise::Vec3 freecam_rot_{};
    vise::Vec3 freecam_vel_{};
    bool prev_freecam_ = false;
    bool freecam_has_state_ = false;
    float last_freecam_fov_ = 60.0f;
    float last_freecam_blur_ = 0.0f;
    float last_freecam_roll_deg_ = 0.0f;
    bool freecam_mouse_dragging_ = false;
    int freecam_last_mouse_x_ = 0;
    int freecam_last_mouse_y_ = 0;
    bool freecam_photo_hid_hud_ = false;
    bool freecam_photo_froze_clock_ = false;
    vise::NativeHandle freecam_frozen_ent_{};
    bool freecam_lock_has_tid_ = false;
    int32_t freecam_lock_tid_ = 0;
    TrainerPerfProfiler perf_profiler_{};
    double last_fps_native_sample_sec_ = -1.0;

    int32_t fp_cam_handle_ = -1;
    bool prev_first_person_ = false;
    bool fp_using_script_cam_ = false;
    float last_fp_fov_ = 75.0f;
    vise::Vec3 last_fp_pos_{};
    vise::Vec3 last_fp_rot_{};
    double fp_clock_sec_ = 0.0;
    double keep_area_clear_timer_ = 0.0;
    CarryRuntime carry_rt_{};

    vise::NativeHandle last_veh_handle_{};
    vise::NativeHandle last_spawned_veh_{};
    vise::NativeHandle diag_last_veh_{};
    std::vector<TrackedBodyguard> bodyguards_;
    mutable std::mutex spawned_npcs_mutex_;
    std::vector<TrackedNpc> spawned_npcs_;
    std::size_t bodyguard_model_cursor_ = 0u;
    std::atomic<std::size_t> bodyguard_count_cached_{0u};
    std::atomic<uint32_t> law_pursuers_cached_{0u};
    double next_law_pursuers_poll_ = 0.0;

    AsyncVehicleSpawn pending_spawn_{};
    tracker_logic::TrackerStripQueue tracker_strip_queue_{};
    vise::NativeHandle addon_handle_{};
    uint64_t addon_hash_{};
    double addon_delete_until_{};
    scarlett::AsyncEntityTask vehicle_spawn_task_{};
    AsyncWeaponAcquire pending_weapon_{};
    std::deque<QueuedWeaponAcquire> pending_weapon_kit_queue_;
    std::string pending_kit_name_;
    int pending_kit_granted_ = 0;
    AsyncTeleport pending_tp_{};
    NitrousRuntime nitrous_{};
    AsyncObjectSpawn pending_obj_spawn_{};
    AsyncPedMorph pending_ped_morph_{};
    AsyncBodyguardSpawn pending_bg_spawn_{};
    AsyncNpcSpawn pending_npc_spawn_{};
    AsyncWardrobeOp pending_wardrobe_op_{};
    HoverPreview hover_preview_;
    std::vector<DeferredOutfitCollection> deferred_outfit_collections_{};
    HoverPreviewSelection hover_preview_selection_{}; // Protected by state_mutex_.
    PendingOutfitStrip pending_outfit_strip_{};
    PendingLiveDressCleanup pending_live_dress_cleanup_{};
    PendingProtagBring pending_protag_bring_{};
    std::vector<uint32_t> live_dressed_items_;
    // Random outfit equips, issued one item at a time from the script tick (issue #42).
    struct PendingRandomOutfit {
        std::vector<std::pair<uint32_t, std::string>> items;
        std::size_t next = 0u;
        int cooldown_ticks = 0;
        uint32_t protagonist_hash = 0u; // cancel if the player switches protagonist mid-roll
    };
    PendingRandomOutfit pending_random_outfit_{};
    wardrobe_random::RandomLastPicks wardrobe_random_last_picks_{};
    wardrobe_random::WardrobeRng wardrobe_random_rng_{static_cast<uint64_t>(
        std::chrono::steady_clock::now().time_since_epoch().count())};
    uint32_t live_dressed_protag_ = 0u;
    AsyncCannonVehicle pending_cannon_veh_{};
    // Separate from pending_cannon_veh_ so clearing the shot cannot leak a pin.
    scarlett::AsyncEntityTask cannon_spawn_task_{};
    QueuedCannonShot queued_cannon_shot_{};
    std::vector<CannonImpulse> cannon_impulses_;
    uint64_t cannon_preloaded_model_ = 0u;
    std::vector<TrackedBookmarkBlip> bookmark_blips_;
    std::vector<TrackedVehicleBlip> spawned_vehicle_blips_;
    std::vector<SpawnedObjectEntry> spawned_objects_;
    SaveProtection save_protection_{};
    bool save_protection_enabled_ = true;
    SaveWarning save_warning_ = SaveWarning::none;
    SaveWarningBannerClock save_warning_banner_{};
    uint32_t watched_story_node_ = 0;
    bool watched_story_is_pass_ = false;
    std::chrono::steady_clock::time_point next_story_active_poll_{};
    PropSetPlayback prop_set_playback_;
    std::vector<GarageHandling> garage_handling_;
    vise::NativeHandle active_garage_vehicle_{};
    VehicleHandlingTuning previous_handling_{};
    float previous_top_speed_mult_ = 1.0f;
    vise::NativeHandle original_protagonist_ped_{};
    uint64_t original_protagonist_model_hash_ = 0u;
    uint32_t original_protagonist_perschar_hash_ = 0u;
    bool original_protagonist_hidden_ = false;
    std::vector<vise::NativeHandle> morphed_temp_peds_;
    std::deque<vise::NativeHandle> cannon_vehicles_;
    uint32_t saved_outfit_collection_ = kInvalidOutfitCollection;
    bool facial_mood_applied_ = false;

    // Script-thread-only runtime state for Animation Player, Mission Replay, and Core Stats.
    anims::AnimRequestState anim_request_{};
    anims::AnimRequestState spawned_npc_anim_request_{};
    vise::NativeHandle spawned_npc_anim_target_{};
    custom_anims::CustomAnimCatalog custom_anim_catalog_{};
    vise_handle_t anim_registered_event_{};
    // Pause menu Quit Game row. The mutex only guards the handle and the confirm gate;
    // host calls are never made while it is held (an unregister drains in-flight selects).
    std::mutex pause_quit_mutex_;
    vise_handle_t pause_quit_handle_{};
    pause_quit::ConfirmGate pause_quit_gate_{};
    std::atomic<bool> pause_quit_exiting_{false};
    double pause_quit_next_attempt_ = 0.0; // script thread only
    bool pause_quit_warned_ = false;       // script thread only
    vise_handle_t anim_catalog_event_{};
    missions::MissionStreamState mission_stream_{};
    double mission_poll_timer_sec_ = 0.0;
    double core_stats_poll_timer_sec_ = 0.0;
    training::TrainingRuntime training_rt_{};
    sandbox::SandboxRuntime sandbox_rt_{};
    // Script-thread only. Toggles live in chaos_ under state_mutex_.
    chaos_logic::Runtime chaos_rt_{};
    std::array<scarlett::AsyncEntityTask, 4> chaos_gives_{};

    double uptime_seconds_ = 0.0;
    bool crash_guard_active_ = false;
    std::atomic<bool> shutting_down_{false};
    std::atomic<bool> menu_open_{false};
    std::string open_menu_page_; // Guarded by state_mutex_. Empty when the menu is closed.
    std::atomic<uint64_t> script_tick_count_{0};
    std::atomic<std::chrono::steady_clock::time_point> last_script_tick_{};
    std::atomic<bool> warned_waiting_for_script_{false};
    std::atomic<bool> menu_search_active_{false};
    bool menu_control_suppressed_ = false;
    struct DevStateSnapshot {
        HoverPreview::DebugState hover{};
        bool ped_valid = false;
        uint32_t protagonist_hash = 0u;
        bool outfit_read_ok = false;
        std::vector<uint32_t> outfit_items{};
        bool live_dress_cleanup_active = false;
        bool outfit_strip_active = false;
        bool wardrobe_op_active = false;
    };
    mutable std::mutex dev_state_mutex_;
    DevStateSnapshot dev_state_snapshot_{};
    double dev_outfit_poll_timer_sec_ = 0.0;
    uint64_t dev_outfit_last_event_sig_ = 0u;
    std::atomic<int64_t> dev_state_requested_until_ns_{0};
    bool prev_hud_menu_open_ = false;

    friend struct TrainerTestAccess;
};

} // namespace vise_menu
