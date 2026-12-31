#pragma once
#include <cstdint>

namespace vise_menu {

// 1.0.2.1 only. The game stores the last applied (or initial) preset next
// to the kit. See https://kerosene.gg/research/vehicles/models-and-variants/
struct VehicleFactoryState {
    uint32_t kit = 0;
    uint32_t preset = 0;
    bool operator==(const VehicleFactoryState&) const = default;
    bool complete() const noexcept {
        return kit && kit != UINT32_MAX && preset && preset != UINT32_MAX;
    }
};
static_assert(sizeof(VehicleFactoryState) == 8);

template<class Reader>
VehicleFactoryState read_factory_state(uintptr_t component, Reader read) {
    VehicleFactoryState state{};
    if (!component || component > UINTPTR_MAX - 0x2E8u ||
        !read(component + 0x2E0u, state) || !state.kit || state.kit == UINT32_MAX) return {};
    if (state.preset == UINT32_MAX) state.preset = 0;
    return state;
}

} // namespace vise_menu
