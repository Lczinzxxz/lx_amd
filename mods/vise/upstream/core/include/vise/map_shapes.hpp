#pragma once

#include <cstdint>
#include <string>
#include <vector>

namespace vise::core {

inline constexpr uint32_t kMapSpriteSide = 128u;
inline constexpr uint32_t kMapSpriteMaxInputSide = 2048u;
inline constexpr uint8_t kMapShapeDefaultRim = 8u;
inline constexpr uint8_t kMapShapeMaxRim = 32u;
inline constexpr uint32_t kMapShapeDefaultRimColor = 0xFFFFFFu;
inline constexpr float kMapBlipMinSize = 0.5f;
inline constexpr float kMapBlipMaxSize = 2.0f;
inline constexpr uint32_t kMapStockSafehouseSprite = 0x9386A142u;
inline constexpr uint32_t kMapStockBankSprite = 0x8A7166BCu;

struct MapRgbaImage {
    uint32_t width = 0u;
    uint32_t height = 0u;
    std::vector<uint8_t> pixels; // tight width * height * 4 RGBA8888, straight alpha

    bool valid() const noexcept
    {
        return width > 0u && height > 0u && width <= kMapSpriteMaxInputSide &&
               height <= kMapSpriteMaxInputSide &&
               pixels.size() == static_cast<std::size_t>(width) * height * 4u;
    }
};

enum class MapShapeKind : uint32_t {
    none = 0u,
    safehouse = 1u,
    bank = 2u,
    circle = 3u,
    rounded = 4u,
    diamond = 5u,
    hexagon = 6u,
    shield = 7u,
    pin = 8u,
    silhouette = 9u,
};

enum class MapFitKind : uint32_t {
    inside = 0u,
    contain = 1u,
    cover = 2u,
};

struct MapShapeSpec {
    MapShapeKind shape = MapShapeKind::safehouse;
    MapFitKind fit = MapFitKind::inside;
    uint8_t rim = kMapShapeDefaultRim;
    uint32_t rim_color = kMapShapeDefaultRimColor;
    bool has_ground = false;
    uint32_t ground_color = 0u;
    const MapRgbaImage* silhouette = nullptr;
};

struct BakedMapSprite {
    MapRgbaImage image;
    MapRgbaImage list_image; // populated for pin (head-only list icon)
    float scale = 1.0f;
    bool uses_stock_frame = false;
    uint32_t model_sprite = kMapStockSafehouseSprite;
};

// Bakes a 128x128 RGBA map blip sprite from `source` according to `spec`.
bool bake_map_sprite(
    const MapRgbaImage& source,
    const MapShapeSpec& spec,
    BakedMapSprite& out,
    std::string* error = nullptr) noexcept;

// Computes scaled icon sizes [map/radar, secondary] with finite positive guard.
bool scale_map_blip_icons(
    float normal0,
    float normal1,
    float size,
    float shape_scale,
    float& out0,
    float& out1) noexcept;

} // namespace vise::core
