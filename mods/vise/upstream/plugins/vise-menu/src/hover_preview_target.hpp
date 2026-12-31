#pragma once

#include <cstdint>

namespace vise_menu {

enum class HoverPreviewKind : uint8_t { None, Vehicle, Weapon, Wardrobe };

struct HoverPreviewTarget {
    HoverPreviewKind kind = HoverPreviewKind::None;
    uint64_t hash = 0u;
    uint32_t variant = 0u;

    [[nodiscard]] constexpr uint32_t vehicle_preset() const noexcept { return variant; }
    [[nodiscard]] bool operator==(const HoverPreviewTarget&) const noexcept = default;
};

struct HoverPreviewSelection {
    HoverPreviewTarget target{};
    uint64_t page_revision = 0u;
    int row = -1;

    [[nodiscard]] bool operator==(const HoverPreviewSelection&) const noexcept = default;
};

} // namespace vise_menu
