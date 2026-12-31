#pragma once

#include "saved_entities_io.hpp"
#include "vehicle_handling.hpp"
#include "vehicle_factory_read.hpp"

namespace vise_menu {

inline constexpr std::size_t kMaxGarageMods = 256;
inline constexpr std::size_t kMaxGarageLightGroups = 64;

struct GarageLight {
    uint32_t group = 0;
    bool on = false;
};

struct GarageVehicle {
    std::string name;
    uint64_t model_hash = 0;
    std::string model_name;
    uint32_t factory_preset = 0;
    VehicleFactoryState captured{}; // retained even if the user overrides the preset
    int roof_state = -1;
    int has_tracker = -1; // -1 for legacy saves, infer from installed items
    // The paint finish and colors are encoded by the game's shop item hashes.
    uint32_t primary_paint = 0;
    uint32_t secondary_paint = 0;
    uint32_t pearlescent_paint = 0;
    uint32_t tertiary_paint = 0;
    std::string plate_text;
    int plate_type = 3;
    uint32_t plate_style = 0;
    // Keep every installed item, including wheel finishes, neon kits, and tuning.
    std::vector<uint32_t> mods;
    std::vector<GarageLight> lights;
    VehicleHandlingTuning handling;
    float dirt = 0.0f;
    float interior_dirt = 0.0f;
    float engine_health = 1.0f;
    float body_health = 1.0f;
    float tank_health = 1.0f;
};

// A remembered spawn is evidence only for that exact model/preset pair.
// Never manufacture a live capture or persist a trust flag in the garage file.
inline uint32_t garage_spawn_preset(const GarageVehicle& car, bool listed, const auto& successful_spawns) {
    const auto key = car.factory_preset;
    if (!key || key == UINT32_MAX) return 0;
    if (listed || (car.captured.complete() && car.captured.preset == key)) return key;
    if (!car.captured.preset) {
        for (const auto& spawn : successful_spawns) {
            if (spawn.model == car.model_hash && spawn.preset == key) return key;
        }
    }
    return 0; // No corroboration after reload: restore the saved parts only.
}

// Saved garage uses the shared 256-slot ceiling (saved_entities::kMaxEntries).
class GarageStore : public saved_entities::Store<GarageVehicle> {
public:
    GarageStore();
};

struct GarageRestore {
    GarageVehicle saved;
    bool preset_applied = false;
    bool preset_mismatch = false;
    bool strip_trackers = false;
    bool direct_clone = false;
    bool cleaned = false;
    unsigned tracker_checks = 0;
    bool settling = false;
    bool tracker_blocked = false;
    bool unreadable = false;
    size_t extra_count = 0;
    std::vector<uint32_t> surplus;
    size_t removed = 0;
    std::vector<std::pair<uint32_t,uint32_t>> paint_swaps;
    std::vector<uint32_t> missing;
    std::size_t next = 0;
    unsigned pass = 0;
    double ready_at = 0.0;
    double started = -1.0;
    bool loading = false;
    bool failed = false;
};

struct GarageHandling {
    vise::NativeHandle handle{};
    VehicleHandlingTuning tuning;
    VehicleStanceController stance;
};

} // namespace vise_menu
