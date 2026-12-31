#pragma once

#include <vise.hpp>

#include <cstddef>
#include <cstdint>
#include <string>
#include <vector>

#include "saved_entities_io.hpp"

namespace vise_menu {

struct PropPlacement {
    uint64_t model_hash = 0;
    std::string model_name;
    vise::Vec3 position{};
    vise::Vec3 rotation{};
    bool frozen = true;
    bool dynamic = false;
    bool collision = true;
};

struct PropSet {
    std::string name;
    vise::Vec3 anchor{};
    float heading = 0.0f;
    std::vector<PropPlacement> props;
};

// Saved layouts stay at the original 64-entry cap. The shared file and node
// budgets grew for the 256-slot garage; prop sets did not.
inline constexpr std::size_t kMaxPropSets = 64;

class PropSetStore : public saved_entities::Store<PropSet> {
public:
    PropSetStore();
};

[[nodiscard]] PropPlacement relative_prop_placement(const PropPlacement& prop, const PropSet& set,
                                                   vise::Vec3 anchor, float heading);
[[nodiscard]] bool valid_prop_position(vise::Vec3 position) noexcept;

struct PropSetPlayback {
    std::vector<PropPlacement> props;
    vise::NativeHandle owner{};
    std::size_t next = 0;
    std::size_t spawned = 0;
    double delay = 0.0;
    bool cancelled = false;

    [[nodiscard]] bool active() const { return !props.empty(); }
};

} // namespace vise_menu
