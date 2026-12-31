#pragma once
#include <cstdint>
#include <functional>

namespace vise_menu::art {
enum class Style { Photo, Icon, Ink, Paint };
struct Picture {
    std::uint64_t key = 0;
    Style style = Style::Photo;
    const char* badge = nullptr;
    std::uint32_t primary = 0, secondary = 0;
};

inline constexpr std::uint32_t rgba(std::uint8_t r, std::uint8_t g, std::uint8_t b) noexcept {
    return std::uint32_t(r) | (std::uint32_t(g) << 8) | (std::uint32_t(b) << 16) | 0xff000000u;
}
Picture vehicle(std::uint64_t model, bool variant = false);
Picture vehicle_preset(std::uint64_t model, std::uint32_t preset);
Picture animal(std::uint64_t model);
Picture object(std::uint64_t model);
Picture inventory_icon(std::uint32_t item);
Picture clothing(std::uint32_t item);
using DrawPicture = std::function<bool(Picture, float, float, float, float)>;
} // namespace vise_menu::art
