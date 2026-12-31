#include "vise/map_shapes.hpp"

#include <algorithm>
#include <array>
#include <cmath>
#include <cstddef>
#include <limits>
#include <optional>
#include <utility>

namespace vise::core {
namespace {

constexpr std::size_t kSide = static_cast<std::size_t>(kMapSpriteSide);
constexpr float kMargin = 2.0f;
constexpr float kRadius = static_cast<float>(kSide) / 2.0f - kMargin;
constexpr uint32_t kEdge = 4u;
constexpr std::array<uint8_t, 3> kEdgeColour = {0x14u, 0x14u, 0x14u};
constexpr float kHead = 48.0f;
constexpr int kSamples = 4;
// 124-texel circle draws at 47 px while stock marker heads draw at 49 px on 1.0.2.1.
constexpr float kStockHead = 2.0f * kRadius * 49.0f / 47.0f;
constexpr float kFrameRim = 6.0f;
constexpr float kSqrt2 = 1.4142135623730950488f;
constexpr float kSqrt3 = 1.7320508075688772935f;

struct Bounds {
    std::size_t left = 0u;
    std::size_t top = 0u;
    std::size_t right = 0u;
    std::size_t bottom = 0u;
};

using Rgba = std::array<uint8_t, 4>;
using Rgb = std::array<uint8_t, 3>;

Rgba pixel_at(const MapRgbaImage& image, int64_t x, int64_t y) noexcept
{
    const int64_t cx = std::clamp<int64_t>(x, 0, static_cast<int64_t>(image.width) - 1);
    const int64_t cy = std::clamp<int64_t>(y, 0, static_cast<int64_t>(image.height) - 1);
    const std::size_t offset =
        (static_cast<std::size_t>(cy) * image.width + static_cast<std::size_t>(cx)) * 4u;
    return {image.pixels[offset], image.pixels[offset + 1u], image.pixels[offset + 2u],
            image.pixels[offset + 3u]};
}

uint8_t clamp_byte(float value) noexcept
{
    const float rounded = std::round(value);
    if (rounded <= 0.0f)
        return 0u;
    if (rounded >= 255.0f)
        return 255u;
    return static_cast<uint8_t>(rounded);
}

MapRgbaImage sample_image(
    const MapRgbaImage& picture,
    uint32_t width,
    uint32_t height,
    int64_t sw,
    int64_t sh,
    Rgba ground)
{
    MapRgbaImage out;
    out.width = width;
    out.height = height;
    out.pixels.resize(static_cast<std::size_t>(width) * height * 4u);
    for (std::size_t i = 0u; i < static_cast<std::size_t>(width) * height; ++i) {
        out.pixels[i * 4u + 0u] = ground[0];
        out.pixels[i * 4u + 1u] = ground[1];
        out.pixels[i * 4u + 2u] = ground[2];
        out.pixels[i * 4u + 3u] = ground[3];
    }

    const float pw = static_cast<float>(picture.width);
    const float ph = static_cast<float>(picture.height);
    const int64_t left = (static_cast<int64_t>(width) - sw) / 2;
    const int64_t top = (static_cast<int64_t>(height) - sh) / 2;

    for (int64_t y = 0; y < static_cast<int64_t>(height); ++y) {
        const int64_t sy = y - top;
        if (sy < 0 || sy >= sh)
            continue;
        const float fy = (static_cast<float>(sy) + 0.5f) / static_cast<float>(sh) * ph - 0.5f;
        const float fy_floor = std::floor(fy);
        const int64_t y0 = static_cast<int64_t>(fy_floor);
        const float ty = fy - fy_floor;

        for (int64_t x = 0; x < static_cast<int64_t>(width); ++x) {
            const int64_t sx = x - left;
            if (sx < 0 || sx >= sw)
                continue;
            const float fx = (static_cast<float>(sx) + 0.5f) / static_cast<float>(sw) * pw - 0.5f;
            const float fx_floor = std::floor(fx);
            const int64_t x0 = static_cast<int64_t>(fx_floor);
            const float tx = fx - fx_floor;

            const Rgba c00 = pixel_at(picture, x0, y0);
            const Rgba c10 = pixel_at(picture, x0 + 1, y0);
            const Rgba c01 = pixel_at(picture, x0, y0 + 1);
            const Rgba c11 = pixel_at(picture, x0 + 1, y0 + 1);

            const float w00 = (1.0f - tx) * (1.0f - ty);
            const float w10 = tx * (1.0f - ty);
            const float w01 = (1.0f - tx) * ty;
            const float w11 = tx * ty;
            const float a00 = w00 * static_cast<float>(c00[3]);
            const float a10 = w10 * static_cast<float>(c10[3]);
            const float a01 = w01 * static_cast<float>(c01[3]);
            const float a11 = w11 * static_cast<float>(c11[3]);
            const float a_sum = a00 + a10 + a01 + a11;

            const std::size_t dst =
                (static_cast<std::size_t>(y) * width + static_cast<std::size_t>(x)) * 4u;
            if (a_sum > 0.0f) {
                for (std::size_t c = 0u; c < 3u; ++c) {
                    const float rgb = a00 * static_cast<float>(c00[c]) +
                                      a10 * static_cast<float>(c10[c]) +
                                      a01 * static_cast<float>(c01[c]) +
                                      a11 * static_cast<float>(c11[c]);
                    out.pixels[dst + c] = clamp_byte(rgb / a_sum);
                }
            } else {
                out.pixels[dst + 0u] = 0u;
                out.pixels[dst + 1u] = 0u;
                out.pixels[dst + 2u] = 0u;
            }
            out.pixels[dst + 3u] = clamp_byte(a_sum);
        }
    }
    return out;
}

bool fit_image_on(
    const MapRgbaImage& picture,
    uint32_t width,
    uint32_t height,
    bool cover,
    Rgba ground,
    MapRgbaImage& out)
{
    if (!picture.valid() || width == 0u || height == 0u)
        return false;
    const float pw = static_cast<float>(picture.width);
    const float ph = static_cast<float>(picture.height);
    const float across = static_cast<float>(width) / pw;
    const float down = static_cast<float>(height) / ph;
    const float scale = cover ? std::max(across, down) : std::min(across, down);
    const int64_t sw = std::max<int64_t>(1, static_cast<int64_t>(std::round(pw * scale)));
    const int64_t sh = std::max<int64_t>(1, static_cast<int64_t>(std::round(ph * scale)));
    out = sample_image(picture, width, height, sw, sh, ground);
    return true;
}

bool fit_image(
    const MapRgbaImage& picture,
    uint32_t width,
    uint32_t height,
    bool cover,
    MapRgbaImage& out)
{
    if (!picture.valid())
        return false;
    const Rgba ground = {picture.pixels[0], picture.pixels[1], picture.pixels[2],
                         picture.pixels[3]};
    return fit_image_on(picture, width, height, cover, ground, out);
}

bool resize_image(
    const MapRgbaImage& picture,
    uint32_t width,
    uint32_t height,
    MapRgbaImage& out)
{
    if (!picture.valid() || width == 0u || height == 0u)
        return false;
    out = sample_image(picture, width, height, static_cast<int64_t>(width),
                       static_cast<int64_t>(height), {0u, 0u, 0u, 0u});
    return true;
}

struct Mask {
    std::vector<float> cells;

    Mask() : cells(kSide * kSide, 0.0f) {}

    float at(std::size_t x, std::size_t y) const noexcept
    {
        return cells[y * kSide + x];
    }

    float get(int x, int y) const noexcept
    {
        if (x >= 0 && x < static_cast<int>(kSide) && y >= 0 && y < static_cast<int>(kSide))
            return at(static_cast<std::size_t>(x), static_cast<std::size_t>(y));
        return 0.0f;
    }

    template <typename Pred>
    static Mask of(Pred&& inside)
    {
        Mask mask;
        constexpr float step = 1.0f / static_cast<float>(kSamples);
        constexpr float inv_total = 1.0f / static_cast<float>(kSamples * kSamples);
        for (std::size_t y = 0u; y < kSide; ++y) {
            for (std::size_t x = 0u; x < kSide; ++x) {
                int hits = 0;
                for (int sy = 0; sy < kSamples; ++sy) {
                    const float py = static_cast<float>(y) + (static_cast<float>(sy) + 0.5f) * step;
                    for (int sx = 0; sx < kSamples; ++sx) {
                        const float px =
                            static_cast<float>(x) + (static_cast<float>(sx) + 0.5f) * step;
                        if (inside(px, py))
                            ++hits;
                    }
                }
                mask.cells[y * kSide + x] = static_cast<float>(hits) * inv_total;
            }
        }
        return mask;
    }

    template <typename Pred>
    static Mask unit(Pred&& inside)
    {
        constexpr float centre = static_cast<float>(kSide) / 2.0f;
        return of([&](float x, float y) {
            return inside((x - centre) / kRadius, (y - centre) / kRadius);
        });
    }

    Mask eroded(uint32_t by) const
    {
        const int r = static_cast<int>(by);
        std::vector<std::pair<int, int>> disc;
        for (int dy = -r; dy <= r; ++dy) {
            for (int dx = -r; dx <= r; ++dx) {
                if (dx * dx + dy * dy <= r * r)
                    disc.emplace_back(dx, dy);
            }
        }
        Mask out;
        for (std::size_t y = 0u; y < kSide; ++y) {
            for (std::size_t x = 0u; x < kSide; ++x) {
                float least = at(x, y);
                for (const auto& [dx, dy] : disc) {
                    if (least == 0.0f)
                        break;
                    least = std::min(least, get(static_cast<int>(x) + dx, static_cast<int>(y) + dy));
                }
                out.cells[y * kSide + x] = least;
            }
        }
        return out;
    }

    std::optional<Bounds> bounds() const noexcept
    {
        std::size_t left = kSide;
        std::size_t top = kSide;
        std::size_t right = 0u;
        std::size_t bottom = 0u;
        for (std::size_t y = 0u; y < kSide; ++y) {
            for (std::size_t x = 0u; x < kSide; ++x) {
                if (at(x, y) > 0.0f) {
                    left = std::min(left, x);
                    top = std::min(top, y);
                    right = std::max(right, x + 1u);
                    bottom = std::max(bottom, y + 1u);
                }
            }
        }
        if (left >= right || top >= bottom)
            return std::nullopt;
        return Bounds{left, top, right, bottom};
    }

    // Largest rectangle of `width:height` proportions in fully covered texels.
    std::optional<Bounds> inside(uint32_t width, uint32_t height) const noexcept
    {
        const auto box = bounds();
        if (!box)
            return std::nullopt;
        const std::size_t cx = box->left + box->right;
        const std::size_t cy = box->top + box->bottom;
        const double fw = static_cast<double>(width);
        const double fh = static_cast<double>(height);

        std::optional<Bounds> best;
        double best_scale = 0.0;
        std::size_t best_distance = std::numeric_limits<std::size_t>::max();

        for (std::size_t y = box->top; y < box->bottom; ++y) {
            std::array<bool, kSide> covered{};
            covered.fill(true);
            for (std::size_t end = y + 1u; end <= box->bottom; ++end) {
                for (std::size_t x = box->left; x < box->right; ++x)
                    covered[x] = covered[x] && (at(x, end - 1u) == 1.0f);

                std::size_t x = box->left;
                while (x < box->right) {
                    const std::size_t start = x;
                    while (x < box->right && covered[x])
                        ++x;
                    if (x == start) {
                        ++x;
                        continue;
                    }
                    const double scale = std::min(static_cast<double>(x - start) / fw,
                                                  static_cast<double>(end - y) / fh);
                    const std::size_t w = std::max<std::size_t>(
                        1u, static_cast<std::size_t>(std::round(fw * scale)));
                    const std::size_t h = std::max<std::size_t>(
                        1u, static_cast<std::size_t>(std::round(fh * scale)));
                    const std::size_t max_l = (x >= w) ? (x - w) : start;
                    const std::size_t max_t = (end >= h) ? (end - h) : y;
                    const std::size_t ideal_l = (cx > w) ? ((cx - w) / 2u) : 0u;
                    const std::size_t ideal_t = (cy > h) ? ((cy - h) / 2u) : 0u;
                    const std::size_t l = std::clamp(ideal_l, start, max_l);
                    const std::size_t t = std::clamp(ideal_t, y, max_t);
                    const std::size_t lx = 2u * l + w;
                    const std::size_t ty_center = 2u * t + h;
                    const std::size_t dx = (lx > cx) ? (lx - cx) : (cx - lx);
                    const std::size_t dy = (ty_center > cy) ? (ty_center - cy) : (cy - ty_center);
                    const std::size_t distance = dx * dx + dy * dy;
                    if (scale > best_scale ||
                        (scale == best_scale && distance < best_distance)) {
                        best = Bounds{l, t, l + w, t + h};
                        best_scale = scale;
                        best_distance = distance;
                    }
                }
            }
        }
        return best;
    }
};

bool in_pin_head(float x, float y) noexcept
{
    return x * x + y * y <= kHead * kHead;
}

bool in_pin(float x, float y) noexcept
{
    constexpr float tip = kRadius;
    constexpr float touch = kHead * kHead / tip;
    const float ratio = kHead / tip;
    const float half_width = kHead * std::sqrt(1.0f - ratio * ratio);
    return in_pin_head(x, y) ||
           (y >= touch && y <= tip &&
            std::fabs(x) <= half_width * (tip - y) / (tip - touch));
}

bool build_masks(
    MapShapeKind shape,
    const MapRgbaImage* silhouette,
    Mask& outline,
    Mask& face,
    std::string* error)
{
    constexpr float centre = static_cast<float>(kSide) / 2.0f;
    switch (shape) {
    case MapShapeKind::circle:
        outline = Mask::unit([](float u, float v) { return u * u + v * v <= 1.0f; });
        face = outline;
        return true;
    case MapShapeKind::rounded:
        outline = Mask::unit([](float u, float v) {
            constexpr float k = 0.3f;
            const float au = std::fabs(u);
            const float av = std::fabs(v);
            const float du = std::max(au - (1.0f - k), 0.0f);
            const float dv = std::max(av - (1.0f - k), 0.0f);
            return au <= 1.0f && av <= 1.0f && du * du + dv * dv <= k * k;
        });
        face = outline;
        return true;
    case MapShapeKind::diamond:
        outline = Mask::unit([](float u, float v) {
            return std::fabs(u) + std::fabs(v) <= 1.0f;
        });
        face = outline;
        return true;
    case MapShapeKind::hexagon:
        outline = Mask::unit([](float u, float v) {
            const float au = std::fabs(u);
            const float av = std::fabs(v);
            return au <= kSqrt3 / 2.0f && av <= 1.0f - au / kSqrt3;
        });
        face = outline;
        return true;
    case MapShapeKind::shield:
        outline = Mask::unit([](float u, float v) {
            constexpr float top = -0.92f;
            constexpr float shoulder = 0.1f;
            constexpr float half = 0.86f;
            const float t = (v - shoulder) / (1.0f - shoulder);
            const float bulge = (v <= shoulder) ? 1.0f : (1.0f - t * t);
            return v >= top && v <= 1.0f && std::fabs(u) <= half * bulge;
        });
        face = outline;
        return true;
    case MapShapeKind::pin:
        outline = Mask::of([](float x, float y) { return in_pin(x - centre, y - centre); });
        face = Mask::of([](float x, float y) { return in_pin_head(x - centre, y - centre); });
        return true;
    case MapShapeKind::silhouette: {
        if (!silhouette || !silhouette->valid()) {
            if (error)
                *error = "silhouette mask image is missing or invalid";
            return false;
        }
        MapRgbaImage fitted;
        if (!fit_image_on(*silhouette, kMapSpriteSide, kMapSpriteSide, false,
                          Rgba{0u, 0u, 0u, 0u}, fitted)) {
            if (error)
                *error = "silhouette mask has no pixels";
            return false;
        }
        outline = Mask{};
        for (std::size_t i = 0u; i < kSide * kSide; ++i)
            outline.cells[i] = static_cast<float>(fitted.pixels[i * 4u + 3u]) / 255.0f;
        face = outline;
        return true;
    }
    case MapShapeKind::none:
    case MapShapeKind::safehouse:
    case MapShapeKind::bank:
        break;
    }
    if (error)
        *error = "unsupported shape kind";
    return false;
}

std::array<float, 4> over(std::array<float, 4> under, Rgb colour, float alpha) noexcept
{
    const float a = alpha + under[3] * (1.0f - alpha);
    if (a <= 0.0f)
        return {0.0f, 0.0f, 0.0f, 0.0f};
    const float under_weight = under[3] * (1.0f - alpha);
    return {
        (static_cast<float>(colour[0]) * alpha + under[0] * under_weight) / a,
        (static_cast<float>(colour[1]) * alpha + under[1] * under_weight) / a,
        (static_cast<float>(colour[2]) * alpha + under[2] * under_weight) / a,
        a,
    };
}

bool compose_shape(
    const MapRgbaImage& picture,
    const MapShapeSpec& spec,
    const Mask& outline,
    const Mask& face,
    MapRgbaImage& out,
    std::string* error)
{
    const Mask rim = outline.eroded(kEdge);
    const Mask room = face.eroded(kEdge + static_cast<uint32_t>(spec.rim));
    const Rgba default_ground = {picture.pixels[0], picture.pixels[1], picture.pixels[2],
                                 picture.pixels[3]};
    const Rgba ground = spec.has_ground
                            ? Rgba{static_cast<uint8_t>((spec.ground_color >> 16u) & 0xFFu),
                                   static_cast<uint8_t>((spec.ground_color >> 8u) & 0xFFu),
                                   static_cast<uint8_t>(spec.ground_color & 0xFFu), 255u}
                            : default_ground;

    const std::optional<Bounds> box =
        (spec.fit == MapFitKind::inside) ? room.inside(picture.width, picture.height) : room.bounds();
    if (!box) {
        if (error)
            *error = "the rim leaves the picture no room in its shape";
        return false;
    }

    const uint32_t rw = static_cast<uint32_t>(box->right - box->left);
    const uint32_t rh = static_cast<uint32_t>(box->bottom - box->top);
    MapRgbaImage fitted;
    bool fitted_ok = false;
    switch (spec.fit) {
    case MapFitKind::inside:
        fitted_ok = resize_image(picture, rw, rh, fitted);
        break;
    case MapFitKind::contain:
        fitted_ok = fit_image_on(picture, rw, rh, false, ground, fitted);
        break;
    case MapFitKind::cover:
        fitted_ok = fit_image(picture, rw, rh, true, fitted);
        break;
    }
    if (!fitted_ok) {
        if (error)
            *error = "the picture has no pixels";
        return false;
    }

    const Rgb rim_colour = {
        static_cast<uint8_t>((spec.rim_color >> 16u) & 0xFFu),
        static_cast<uint8_t>((spec.rim_color >> 8u) & 0xFFu),
        static_cast<uint8_t>(spec.rim_color & 0xFFu),
    };

    out.width = kMapSpriteSide;
    out.height = kMapSpriteSide;
    out.pixels.resize(kSide * kSide * 4u);

    for (std::size_t y = 0u; y < kSide; ++y) {
        for (std::size_t x = 0u; x < kSide; ++x) {
            std::array<float, 4> texel = over({0.0f, 0.0f, 0.0f, 0.0f}, kEdgeColour, outline.at(x, y));
            texel = over(texel, rim_colour, rim.at(x, y));
            const float coverage = room.at(x, y);
            if (spec.fit == MapFitKind::inside) {
                texel = over(texel, {ground[0], ground[1], ground[2]},
                             coverage * static_cast<float>(ground[3]) / 255.0f);
            }
            if (x >= box->left && x < box->right && y >= box->top && y < box->bottom) {
                const std::size_t src =
                    ((y - box->top) * fitted.width + (x - box->left)) * 4u;
                texel = over(texel,
                             {fitted.pixels[src], fitted.pixels[src + 1u], fitted.pixels[src + 2u]},
                             coverage * static_cast<float>(fitted.pixels[src + 3u]) / 255.0f);
            }
            const std::size_t dst = (y * kSide + x) * 4u;
            out.pixels[dst + 0u] = clamp_byte(texel[0]);
            out.pixels[dst + 1u] = clamp_byte(texel[1]);
            out.pixels[dst + 2u] = clamp_byte(texel[2]);
            out.pixels[dst + 3u] = clamp_byte(texel[3] * 255.0f);
        }
    }
    return true;
}

Mask opening_mask(MapShapeKind kind)
{
    constexpr float centre = static_cast<float>(kSide) / 2.0f;
    if (kind == MapShapeKind::bank) {
        // Octagon: 59 to a side, top/bottom flats at 57, corners cut at 88.
        return Mask::of([](float x, float y) {
            const float u = std::fabs(x - centre);
            const float v = std::fabs(y - centre);
            return u <= 59.0f - kFrameRim && v <= 57.0f - kFrameRim &&
                   u + v <= 88.0f - kFrameRim * kSqrt2;
        });
    }
    // Safehouse: 58-half-side square with corners rounded 18.
    return Mask::of([](float x, float y) {
        constexpr float half = 58.0f - kFrameRim;
        constexpr float round = 18.0f - kFrameRim;
        const float ax = std::fabs(x - centre);
        const float ay = std::fabs(y - centre);
        const float u = std::max(ax - (half - round), 0.0f);
        const float v = std::max(ay - (half - round), 0.0f);
        return ax <= half && ay <= half && u * u + v * v <= round * round;
    });
}

bool bake_framed(const MapRgbaImage& picture, MapShapeKind kind, MapRgbaImage& out, std::string* error)
{
    const Mask mask = opening_mask(kind);
    const auto box = mask.bounds();
    if (!box) {
        if (error)
            *error = "stock frame opening is empty";
        return false;
    }
    MapRgbaImage fitted;
    if (!fit_image(picture, static_cast<uint32_t>(box->right - box->left),
                   static_cast<uint32_t>(box->bottom - box->top), true, fitted)) {
        if (error)
            *error = "the picture has no pixels";
        return false;
    }
    out.width = kMapSpriteSide;
    out.height = kMapSpriteSide;
    out.pixels.assign(kSide * kSide * 4u, 0u);
    for (std::size_t y = box->top; y < box->bottom; ++y) {
        for (std::size_t x = box->left; x < box->right; ++x) {
            const std::size_t src = ((y - box->top) * fitted.width + (x - box->left)) * 4u;
            const std::size_t dst = (y * kSide + x) * 4u;
            out.pixels[dst + 0u] = fitted.pixels[src + 0u];
            out.pixels[dst + 1u] = fitted.pixels[src + 1u];
            out.pixels[dst + 2u] = fitted.pixels[src + 2u];
            out.pixels[dst + 3u] =
                clamp_byte(static_cast<float>(fitted.pixels[src + 3u]) * mask.at(x, y));
        }
    }
    return true;
}

void set_bake_error(std::string* error, const char* message) noexcept
{
    if (!error)
        return;
    try {
        *error = message;
    } catch (...) {
    }
}

} // namespace

bool bake_map_sprite(
    const MapRgbaImage& source,
    const MapShapeSpec& spec,
    BakedMapSprite& out,
    std::string* error) noexcept
{
    out = {};
    if (!source.valid()) {
        set_bake_error(error, "source image is empty or exceeds 2048x2048");
        return false;
    }
    if (spec.rim > kMapShapeMaxRim || spec.rim_color > 0xFFFFFFu ||
        (spec.has_ground && spec.ground_color > 0xFFFFFFu)) {
        set_bake_error(error, "invalid rim or colour parameter");
        return false;
    }

    try {
        if (spec.shape == MapShapeKind::none) {
            if (!fit_image(source, kMapSpriteSide, kMapSpriteSide, false, out.image)) {
                set_bake_error(error, "the picture has no pixels");
                return false;
            }
            out.scale = 1.0f;
            out.uses_stock_frame = false;
            out.model_sprite = kMapStockSafehouseSprite;
            return true;
        }
        if (spec.shape == MapShapeKind::safehouse || spec.shape == MapShapeKind::bank) {
            if (!bake_framed(source, spec.shape, out.image, error))
                return false;
            out.scale = 1.0f;
            out.uses_stock_frame = true;
            out.model_sprite = (spec.shape == MapShapeKind::bank) ? kMapStockBankSprite
                                                                  : kMapStockSafehouseSprite;
            return true;
        }

        Mask outline;
        Mask face;
        if (!build_masks(spec.shape, spec.silhouette, outline, face, error))
            return false;
        if (!compose_shape(source, spec, outline, face, out.image, error))
            return false;

        const auto face_box = face.bounds();
        if (!face_box) {
            set_bake_error(error, "shape has no covered texels");
            return false;
        }
        const std::size_t face_extent =
            std::max(face_box->right - face_box->left, face_box->bottom - face_box->top);
        out.scale = kStockHead / static_cast<float>(face_extent);
        out.uses_stock_frame = false;
        out.model_sprite = kMapStockSafehouseSprite;

        if (spec.shape == MapShapeKind::pin) {
            constexpr float full_radius = static_cast<float>(kSide) / 2.0f;
            const Mask head_full = Mask::of([](float x, float y) {
                const float dx = x - full_radius;
                const float dy = y - full_radius;
                return dx * dx + dy * dy <= full_radius * full_radius;
            });
            if (!compose_shape(source, spec, head_full, head_full, out.list_image, error))
                return false;
        }
        return true;
    } catch (...) {
        set_bake_error(error, "out of memory while baking map sprite");
        out = {};
        return false;
    }
}

bool scale_map_blip_icons(
    float normal0,
    float normal1,
    float size,
    float shape_scale,
    float& out0,
    float& out1) noexcept
{
    const float multiplier = size * shape_scale;
    const float s0 = normal0 * multiplier;
    const float s1 = normal1 * multiplier;
    if (!std::isfinite(s0) || !std::isfinite(s1) || s0 <= 0.0f || s1 <= 0.0f)
        return false;
    out0 = s0;
    out1 = s1;
    return true;
}

} // namespace vise::core
