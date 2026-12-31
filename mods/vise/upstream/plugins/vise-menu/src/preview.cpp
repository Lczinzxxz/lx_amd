#include "preview.hpp"
#include "factory_versions.hpp"
#include "preview_data.hpp"

namespace vise_menu::art {
namespace {
constexpr std::uint64_t kTexLowlinePolice    = 0x78C31B5EE1F4DBC4ULL; // grid_sml_l_veh_lowline_police
constexpr std::uint64_t kTexStanierG2Taxi    = 0xD8C0E56EC5D2FD4CULL; // grid_sml_l_veh_stanierg2_taxi
constexpr std::uint64_t kTexCoastguardPolice = 0x39C1DF701A8334E9ULL; // grid_sml_l_veh_coastguard_police
} // namespace

Picture vehicle(uint64_t model, bool variant) {
    return {lookup(cars, model), Style::Photo, variant ? "BASE MODEL" : nullptr};
}
Picture vehicle_preset(uint64_t model, uint32_t preset) {
    if (preset == 0u) {
        return vehicle(model, false);
    }
    const factory::Model* fm = nullptr;
    const factory::Version* fv = nullptr;
    if (factory::find_version_by_preset(preset, fm, fv) && fv != nullptr && fv->alt_kit != 0u) {
        if (fv->alt_kit == 0x5542604Eu) return {kTexLowlinePolice, Style::Photo, nullptr};
        if (fv->alt_kit == 0xC9034744u) return {kTexStanierG2Taxi, Style::Photo, nullptr};
        if (fv->alt_kit == 0x6E7BB6C7u) return {kTexCoastguardPolice, Style::Photo, nullptr};
    }
    return vehicle(model, true);
}
Picture animal(uint64_t model) {
    return {lookup(animals, model), Style::Photo, "SPECIES"};
}
Picture object(uint64_t model) {
    return {lookup(props, model), Style::Icon, "ITEM ICON"};
}
Picture inventory_icon(uint32_t item) {
    return {lookup(inventory, item), Style::Icon};
}
Picture clothing(uint32_t item) {
    if (const auto photo = lookup(styles, item)) return {photo, Style::Icon};
    if (const auto ink = lookup(tattoos, item)) return {ink, Style::Ink};
    return {lookup(categoryIcons, item), Style::Icon, "CATEGORY ICON"};
}
} // namespace vise_menu::art
