#include "garage_store.hpp"

namespace vise_menu {
namespace {

using saved_entities::Value;
using saved_entities::quote;
using saved_entities::read;

bool read_handling(const Value& value, VehicleHandlingTuning& t) {
    if (!read(value["drift"], t.drift_mode) || !read(value["power"], t.power_mult) ||
        !read(value["top_speed_pct"], t.top_speed_boost_pct) ||
        !read(value["brake_strength"], t.brake_strength) || !read(value["brake_bias"], t.brake_bias) ||
        !read(value["front_height_mm"], t.front_height_mm) || !read(value["rear_height_mm"], t.rear_height_mm) ||
        !read(value["front_camber_deg"], t.front_camber_deg) || !read(value["rear_camber_deg"], t.rear_camber_deg) ||
        !read(value["front_track_mm"], t.front_track_mm) || !read(value["rear_track_mm"], t.rear_track_mm)) return false;
    t = sanitize_vehicle_handling_tuning(t);
    return true;
}

bool read_fraction(const Value& value, float& f) {
    return read(value, f) && f >= 0.0f && f <= 1.0f;
}

bool read_vehicle(const Value& value, GarageVehicle& v) {
    if (!read(value["name"], v.name) || !saved_entities::read_model_hash(value["model_hash"], v.model_hash) ||
        !read(value["model_name"], v.model_name) || v.model_name.empty() || v.model_name.size() > 128 ||
        !read(value["primary_paint"], v.primary_paint) || !read(value["secondary_paint"], v.secondary_paint) ||
        !read(value["pearlescent_paint"], v.pearlescent_paint) || !read(value["tertiary_paint"], v.tertiary_paint) ||
        !read(value["plate_text"], v.plate_text) || v.plate_text != loadout_detail::sanitize_plate(v.plate_text) ||
        !read(value["plate_type"], v.plate_type) || v.plate_type < 0 || v.plate_type > 3 ||
        !read(value["plate_style"], v.plate_style) || !read_handling(value["handling"], v.handling) ||
        !read_fraction(value["dirt"], v.dirt) || !read_fraction(value["interior_dirt"], v.interior_dirt) ||
        !read_fraction(value["engine_health"], v.engine_health) || !read_fraction(value["body_health"], v.body_health) ||
        !read_fraction(value["tank_health"], v.tank_health)) return false;

    const auto& preset = value["factory_preset"];
    if (!preset.key.empty() && !read(preset, v.factory_preset)) return false;

    const auto& kit = value["captured_kit"];
    const auto& origin = value["captured_preset"];
    if ((!kit.key.empty() && !read(kit, v.captured.kit)) ||
        (!origin.key.empty() && !read(origin, v.captured.preset)) ||
        v.captured.kit == UINT32_MAX || (v.captured.preset && !v.captured.complete())) return false;
    const auto& roof = value["roof_state"];
    if (!roof.key.empty() && (!read(roof, v.roof_state) ||
        (v.roof_state != -1 && v.roof_state != 0 && v.roof_state != 2))) return false;
    const auto& tracker = value["has_tracker"];
    if (!tracker.key.empty() && (!read(tracker, v.has_tracker) ||
        v.has_tracker < -1 || v.has_tracker > 1)) return false;
    const auto& mods = value["mods"];
    if (!mods.is('[') || mods.children.size() > kMaxGarageMods) return false;
    for (const auto& entry : mods.children) {
        uint32_t hash = 0;
        if (!read(entry, hash) || hash == 0 || std::ranges::find(v.mods, hash) != v.mods.end()) return false;
        v.mods.push_back(hash);
    }
    for (auto item : {v.primary_paint, v.secondary_paint, v.pearlescent_paint, v.tertiary_paint, v.plate_style}) {
        if (item != 0 && std::ranges::find(v.mods, item) == v.mods.end()) return false;
    }

    const auto& lights = value["lights"];
    if (!lights.is('[') || lights.children.size() > kMaxGarageLightGroups) return false;
    for (const auto& entry : lights.children) {
        GarageLight light;
        if (!read(entry["group"], light.group) || light.group == 0 || !read(entry["on"], light.on) ||
            std::ranges::find(v.lights, light.group, &GarageLight::group) != v.lights.end()) return false;
        v.lights.push_back(light);
    }
    return true;
}

void write_vehicle(std::ostream& out, const GarageVehicle& v) {
    out << "{\"name\": " << quote(v.name) << ", \"model_hash\": ";
    saved_entities::write_model_hash(out, v.model_hash);
    out << ", \"model_name\": " << quote(v.model_name)
        << ", \"factory_preset\": " << v.factory_preset
        << ", \"captured_kit\": " << v.captured.kit << ", \"captured_preset\": " << v.captured.preset
        << ", \"roof_state\": " << v.roof_state << ", \"has_tracker\": " << v.has_tracker
        << ", \"primary_paint\": " << v.primary_paint << ", \"secondary_paint\": " << v.secondary_paint
        << ", \"pearlescent_paint\": " << v.pearlescent_paint << ", \"tertiary_paint\": " << v.tertiary_paint
        << ", \"plate_text\": " << quote(v.plate_text) << ", \"plate_type\": " << v.plate_type
        << ", \"plate_style\": " << v.plate_style
        << ", \"dirt\": " << v.dirt << ", \"interior_dirt\": " << v.interior_dirt
        << ", \"engine_health\": " << v.engine_health << ", \"body_health\": " << v.body_health
        << ", \"tank_health\": " << v.tank_health << ", \"mods\": [";
    for (std::size_t i = 0; i < v.mods.size(); ++i) out << (i == 0 ? "" : ", ") << v.mods[i];
    out << "], \"lights\": [";
    for (std::size_t i = 0; i < v.lights.size(); ++i) {
        const auto& light = v.lights[i];
        out << (i == 0 ? "" : ", ") << "{\"group\": " << light.group << ", \"on\": " << light.on << '}';
    }
    const auto& t = v.handling;
    out << "], \"handling\": {\"drift\": " << t.drift_mode << ", \"power\": " << t.power_mult
        << ", \"top_speed_pct\": " << t.top_speed_boost_pct
        << ", \"brake_strength\": " << t.brake_strength << ", \"brake_bias\": " << t.brake_bias
        << ", \"front_height_mm\": " << t.front_height_mm << ", \"rear_height_mm\": " << t.rear_height_mm
        << ", \"front_camber_deg\": " << t.front_camber_deg << ", \"rear_camber_deg\": " << t.rear_camber_deg
        << ", \"front_track_mm\": " << t.front_track_mm << ", \"rear_track_mm\": " << t.rear_track_mm << "}}";
}

} // namespace

GarageStore::GarageStore()
    : Store(L"vise-menu-garage.json", "vehicles", read_vehicle, write_vehicle,
            saved_entities::kMaxEntries, 2, 1) {}

} // namespace vise_menu
