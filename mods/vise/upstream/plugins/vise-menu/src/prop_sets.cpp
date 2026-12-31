#include "prop_sets.hpp"

#include "object_ped_catalog.hpp"

#include <numbers>

namespace vise_menu {
namespace {

using saved_entities::Value;
using saved_entities::read;

bool read_vector(const Value& value, vise::Vec3& vec) {
    return value.is('[') && value.children.size() == 3 &&
           read(value.children[0], vec.x) && read(value.children[1], vec.y) && read(value.children[2], vec.z);
}

void write_vector(std::ostream& out, vise::Vec3 vec) {
    out << '[' << vec.x << ", " << vec.y << ", " << vec.z << ']';
}

bool read_set(const Value& value, PropSet& set) {
    if (!read(value["name"], set.name) || !read_vector(value["anchor"], set.anchor) || !valid_prop_position(set.anchor) ||
        !read(value["heading"], set.heading)) return false;
    const auto& props = value["props"];
    if (!props.is('[') || props.children.empty() || props.children.size() > kMaxSpawnedObjects) return false;
    for (const auto& saved : props.children) {
        PropPlacement prop;
        if (!saved_entities::read_model_hash(saved["model_hash"], prop.model_hash) ||
            !read(saved["model_name"], prop.model_name) || prop.model_name.empty() || prop.model_name.size() > 128 ||
            !read_vector(saved["position"], prop.position) || !valid_prop_position(prop.position) ||
            !read_vector(saved["rotation"], prop.rotation) ||
            !read(saved["frozen"], prop.frozen) || !read(saved["dynamic"], prop.dynamic) ||
            !read(saved["collision"], prop.collision)) return false;
        set.props.push_back(std::move(prop));
    }
    return true;
}

void write_set(std::ostream& out, const PropSet& set) {
    out << "{\"name\": " << saved_entities::quote(set.name) << ", \"anchor\": ";
    write_vector(out, set.anchor);
    out << ", \"heading\": " << set.heading << ", \"props\": [";
    for (std::size_t i = 0; i < set.props.size(); ++i) {
        const auto& prop = set.props[i];
        out << (i == 0 ? "\n      " : ",\n      ") << "{\"model_hash\": ";
        saved_entities::write_model_hash(out, prop.model_hash);
        out << ", \"model_name\": " << saved_entities::quote(prop.model_name) << ", \"position\": ";
        write_vector(out, prop.position);
        out << ", \"rotation\": ";
        write_vector(out, prop.rotation);
        out << ", \"frozen\": " << prop.frozen << ", \"dynamic\": " << prop.dynamic
            << ", \"collision\": " << prop.collision << '}';
    }
    out << "\n    ]}";
}

} // namespace

PropSetStore::PropSetStore()
    : Store(L"vise-menu-propsets.json", "sets", read_set, write_set, kMaxPropSets) {}

bool valid_prop_position(vise::Vec3 position) noexcept {
    // Same world bounds as the trainer's saved locations and loadouts.
    constexpr float world_limit = 50000.0f;
    return std::fabs(position.x) <= world_limit && std::fabs(position.y) <= world_limit &&
           std::fabs(position.z) <= world_limit;
}

PropPlacement relative_prop_placement(const PropPlacement& prop, const PropSet& set,
                                      vise::Vec3 anchor, float heading) {
    constexpr float full_turn = 2.0f * std::numbers::pi_v<float>;
    const float yaw = std::remainder(heading - set.heading, full_turn);
    const float c = std::cos(yaw);
    const float s = std::sin(yaw);
    const float x = prop.position.x - set.anchor.x;
    const float y = prop.position.y - set.anchor.y;

    PropPlacement result = prop;
    result.position = {anchor.x + c * x - s * y, anchor.y + s * x + c * y,
                       anchor.z + (prop.position.z - set.anchor.z)};
    // Rotation order 2 (ZXY) lets a world-space yaw compose on the Z angle.
    result.rotation.z = std::remainder(prop.rotation.z + yaw, full_turn);
    return result;
}

} // namespace vise_menu
