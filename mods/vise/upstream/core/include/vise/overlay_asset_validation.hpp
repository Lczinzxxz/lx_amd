#pragma once

#include <algorithm>
#include <cctype>
#include <cmath>
#include <cstddef>
#include <cstdint>
#include <filesystem>
#include <initializer_list>
#include <iterator>
#include <limits>
#include <span>
#include <string>
#include <string_view>
#include <system_error>
#include <vector>

namespace vise::core {

inline constexpr std::size_t kMaxAssetRelativePathBytes = 1024u;
// Resolved package asset paths reach the bridge as absolute filesystem paths,
// which are longer than the relative input by the length of the packages root.
inline constexpr std::size_t kMaxAssetPathBytes = 4096u;
inline constexpr uint64_t kMaxFontFileBytes = 32ull * 1024ull * 1024ull;
inline constexpr uint32_t kMaxOverlayImageDim = 4096u;
inline constexpr uint64_t kMaxOverlayImagePixels = 16ull * 1024ull * 1024ull;
inline constexpr uint32_t kMaxLiveCanvasDim = 1024u;
inline constexpr uint64_t kMaxLiveCanvasPixels = 1024ull * 1024ull;
inline constexpr std::size_t kMaxLiveCanvases = 16u;
// The ViceHook bridge's full-viewport picture (one per overlay, not counted in kMaxLiveCanvases).
inline constexpr uint32_t kMaxCompatLayerDim = 8192u;
inline constexpr uint64_t kMaxCompatLayerPixels = 40ull * 1024ull * 1024ull;
inline constexpr float kMinFontSizePx = 6.0f;
inline constexpr float kMaxFontSizePx = 128.0f;
inline constexpr float kMaxFontRasterizerDensity = 4.0f;
// Pixel sizes the default font is baked at for the plugin draw_text API, so text
// is drawn from glyphs rasterised at (or within an eighth of) the size asked for.
inline constexpr float kDrawTextSizesPx[] = {11.0f, 12.0f, 13.0f, 14.0f, 15.0f, 16.0f,
                                             18.0f, 20.0f, 24.0f, 28.0f, 32.0f, 40.0f};

inline bool validate_live_canvas_dimensions(uint32_t width, uint32_t height) noexcept
{
    if (width == 0u || height == 0u ||
        width > kMaxLiveCanvasDim || height > kMaxLiveCanvasDim) {
        return false;
    }
    const uint64_t pixels = static_cast<uint64_t>(width) * static_cast<uint64_t>(height);
    return pixels > 0u && pixels <= kMaxLiveCanvasPixels;
}

// The game atlas is one static picture (2048x1024), not a live canvas.
inline bool validate_static_atlas_dimensions(uint32_t width, uint32_t height) noexcept
{
    if (width == 0u || height == 0u ||
        width > kMaxOverlayImageDim || height > kMaxOverlayImageDim) {
        return false;
    }
    const uint64_t pixels = static_cast<uint64_t>(width) * static_cast<uint64_t>(height);
    return pixels > 0u && pixels <= kMaxOverlayImagePixels;
}

inline bool validate_live_canvas_update(uint32_t width,
                                        uint32_t height,
                                        std::size_t byte_len,
                                        uint32_t stride_bytes,
                                        uint32_t& out_effective_stride) noexcept
{
    out_effective_stride = 0u;
    if (!validate_live_canvas_dimensions(width, height))
        return false;
    const uint64_t tight_row = static_cast<uint64_t>(width) * 4ull;
    const uint64_t stride = (stride_bytes == 0u) ? tight_row : static_cast<uint64_t>(stride_bytes);
    if (stride < tight_row || stride > static_cast<uint64_t>(kMaxLiveCanvasDim) * 16ull)
        return false;
    const uint64_t required =
        stride * static_cast<uint64_t>(height - 1u) + tight_row;
    if (required > static_cast<uint64_t>(byte_len))
        return false;
    out_effective_stride = static_cast<uint32_t>(stride);
    return true;
}

inline bool validate_normalized_rect(float x, float y, float w, float h) noexcept
{
    if (!std::isfinite(x) || !std::isfinite(y) || !std::isfinite(w) || !std::isfinite(h))
        return false;
    if (x < 0.0f || y < 0.0f || x >= 1.0f || y >= 1.0f ||
        w <= 0.0f || h <= 0.0f || w > 1.0001f || h > 1.0001f)
        return false;
    if (x + w > 1.0001f || y + h > 1.0001f)
        return false;
    return true;
}

inline bool are_finite_floats(std::initializer_list<float> values) noexcept
{
    for (float v : values) {
        if (!std::isfinite(v))
            return false;
    }
    return true;
}

inline bool utf8_to_path(std::string_view utf8, std::filesystem::path& out)
{
    if (utf8.find('\0') != std::string_view::npos)
        return false;
    std::u8string u8;
    u8.reserve(utf8.size());
    for (char ch : utf8)
        u8.push_back(static_cast<char8_t>(static_cast<unsigned char>(ch)));
    try {
        out = std::filesystem::path(std::move(u8));
    } catch (const std::system_error&) {
        out.clear();
        return false;
    }
    return true;
}

inline bool has_allowed_extension(const std::filesystem::path& target,
                                  std::initializer_list<std::string_view> allowed_lower)
{
    const std::u8string ext_u8 = target.extension().u8string();
    std::string ext(reinterpret_cast<const char*>(ext_u8.data()), ext_u8.size());
    for (char& c : ext)
        c = static_cast<char>(std::tolower(static_cast<unsigned char>(c)));
    for (std::string_view allowed : allowed_lower) {
        if (ext == allowed)
            return true;
    }
    return false;
}

inline bool is_windows_drive_or_unc_prefix(std::string_view path) noexcept
{
    if (path.size() >= 2u &&
        std::isalpha(static_cast<unsigned char>(path[0])) != 0 &&
        path[1] == ':') {
        return true;
    }
    if (path.size() >= 2u &&
        ((path[0] == '\\' && path[1] == '\\') || (path[0] == '/' && path[1] == '/'))) {
        return true;
    }
    return false;
}

// Resolves `relative_path` under `asset_root` and verifies that the canonical
// target is a regular file strictly contained inside `asset_root`.
inline bool resolve_contained_asset_path(const std::filesystem::path& asset_root,
                                         std::string_view relative_path,
                                         std::filesystem::path& out_target)
{
    if (relative_path.empty() || relative_path.size() > kMaxAssetRelativePathBytes ||
        asset_root.empty() || is_windows_drive_or_unc_prefix(relative_path)) {
        return false;
    }

    std::filesystem::path rel_input;
    if (!utf8_to_path(relative_path, rel_input))
        return false;
    if (rel_input.empty() || rel_input.is_absolute() ||
        rel_input.has_root_name() || rel_input.has_root_directory()) {
        return false;
    }

    std::error_code ec;
    const std::filesystem::path root = std::filesystem::weakly_canonical(asset_root, ec);
    if (ec || root.empty())
        return false;

    const std::filesystem::path target = std::filesystem::weakly_canonical(root / rel_input, ec);
    if (ec || target.empty() || target == root)
        return false;

    const std::filesystem::path rel = std::filesystem::relative(target, root, ec);
    if (ec || rel.empty() || rel == "." || rel.is_absolute())
        return false;
    for (const auto& part : rel) {
        if (part == "..")
            return false;
    }

    if (!std::filesystem::is_regular_file(target, ec) || ec)
        return false;

    out_target = target;
    return true;
}

// Resolves a package-owned asset path: a file below
// `<packages_root>/<package id>/assets/...`. Absolute and package-relative
// inputs are both accepted; the canonical target must stay under the packages
// root, pass through an `assets` component directly below a non-empty package
// directory, and be a regular file. Symlinks that escape are refused by the
// canonical containment check.
inline bool resolve_contained_package_asset_path(
    const std::filesystem::path& packages_root,
    std::string_view path,
    std::filesystem::path& out_target)
{
    if (path.empty() || packages_root.empty())
        return false;

    std::filesystem::path input;
    if (!utf8_to_path(path, input))
        return false;
    if (input.empty())
        return false;
    // A package-relative input is bounded like every other relative asset path;
    // the absolute path the Luau adapter passes after expansion is bounded only
    // by the filesystem path limit. Containment is checked below either way.
    if (path.size() > (input.is_absolute() ? kMaxAssetPathBytes : kMaxAssetRelativePathBytes))
        return false;

    std::error_code ec;
    const std::filesystem::path root = std::filesystem::weakly_canonical(packages_root, ec);
    if (ec || root.empty())
        return false;

    const std::filesystem::path candidate =
        input.is_absolute() ? input : root / input;
    const std::filesystem::path target = std::filesystem::weakly_canonical(candidate, ec);
    if (ec || target.empty() || target == root)
        return false;

    const std::filesystem::path rel = std::filesystem::relative(target, root, ec);
    if (ec || rel.empty() || rel == "." || rel.is_absolute())
        return false;

    std::vector<std::filesystem::path> parts;
    for (const auto& part : rel) {
        if (part == ".." || part.empty() || part == ".")
            return false;
        parts.push_back(part);
    }
    // <id>/assets/<file> at minimum.
    if (parts.size() < 3u || parts[1] != "assets")
        return false;

    if (!std::filesystem::is_regular_file(target, ec) || ec)
        return false;

    out_target = target;
    return true;
}

// Overlay roots: the first entry is the flat scripts root (relative paths
// only, exactly as before); each later entry is a package root whose
// `<id>/assets/...` paths are allowed.
inline bool resolve_overlay_asset_path(const std::vector<std::filesystem::path>& asset_roots,
                                       std::string_view relative_path,
                                       std::filesystem::path& out_target)
{
    if (asset_roots.empty())
        return false;
    if (resolve_contained_asset_path(asset_roots.front(), relative_path, out_target))
        return true;
    for (std::size_t i = 1u; i < asset_roots.size(); ++i) {
        if (resolve_contained_package_asset_path(asset_roots[i], relative_path, out_target))
            return true;
    }
    return false;
}

inline float normalize_font_size_px(float size_px) noexcept
{
    if (!std::isfinite(size_px) || size_px < kMinFontSizePx || size_px > kMaxFontSizePx)
        return 0.0f;
    const float rounded = std::round(size_px * 2.0f) * 0.5f;
    if (!std::isfinite(rounded) || rounded < kMinFontSizePx || rounded > kMaxFontSizePx)
        return 0.0f;
    return rounded;
}

// The overlay lays out in the window's client space and scales the draw data up
// onto a larger backbuffer; rasterise glyphs for the size they end up on screen.
inline float scaled_font_density(float density, float ui_scale) noexcept
{
    if (!std::isfinite(density) || density < 0.5f)
        density = 1.0f;
    if (!std::isfinite(ui_scale) || ui_scale < 1.0f)
        ui_scale = 1.0f;
    return std::min(density * ui_scale, std::max(density, kMaxFontRasterizerDensity));
}

// Regular, semibold and bold (VISE_TEXT_WEIGHT_*); anything else draws regular.
inline constexpr std::size_t kTextWeightCount = 3u;

inline std::size_t text_weight_index(int32_t weight) noexcept
{
    return weight >= 0 && static_cast<std::size_t>(weight) < kTextWeightCount
               ? static_cast<std::size_t>(weight)
               : 0u;
}

inline std::size_t nearest_draw_text_size(float size_px) noexcept
{
    std::size_t best = 0u;
    if (!std::isfinite(size_px) || size_px <= 0.0f)
        size_px = 16.0f;
    float best_ratio = std::numeric_limits<float>::max();
    for (std::size_t i = 0u; i < std::size(kDrawTextSizesPx); ++i) {
        const float baked = kDrawTextSizesPx[i];
        const float ratio = baked > size_px ? baked / size_px : size_px / baked;
        if (ratio < best_ratio) {
            best_ratio = ratio;
            best = i;
        }
    }
    return best;
}

inline bool validate_font_file_size(uint64_t file_size) noexcept
{
    return file_size > 0u && file_size <= kMaxFontFileBytes;
}

inline bool validate_compat_layer_dimensions(uint32_t width, uint32_t height) noexcept
{
    return width != 0u && height != 0u && width <= kMaxCompatLayerDim && height <= kMaxCompatLayerDim &&
           static_cast<uint64_t>(width) * static_cast<uint64_t>(height) <= kMaxCompatLayerPixels;
}

// Validates DX12 GetCopyableFootprints outputs for a 32bpp RGBA texture before
// passing the mapped upload buffer to WIC CopyPixels. Sets `out_copy_buffer_bytes`
// to the exact mapped buffer size (`total_size`) so CopyPixels never receives a
// byte count exceeding the allocated upload resource.
inline bool validate_image_copy_footprint(uint32_t width,
                                          uint32_t height,
                                          uint32_t row_pitch,
                                          uint64_t row_size,
                                          uint64_t total_size,
                                          uint64_t offset,
                                          uint32_t& out_copy_buffer_bytes,
                                          uint32_t max_dim = kMaxOverlayImageDim,
                                          uint64_t max_pixels = kMaxOverlayImagePixels) noexcept
{
    out_copy_buffer_bytes = 0u;
    if (width == 0u || height == 0u || width > max_dim || height > max_dim) {
        return false;
    }
    const uint64_t pixels = static_cast<uint64_t>(width) * static_cast<uint64_t>(height);
    if (pixels > max_pixels)
        return false;

    const uint64_t min_row_bytes = static_cast<uint64_t>(width) * 4u;
    if (row_size < min_row_bytes || static_cast<uint64_t>(row_pitch) < row_size)
        return false;
    if (offset != 0u || total_size == 0u ||
        total_size > static_cast<uint64_t>(std::numeric_limits<uint32_t>::max())) {
        return false;
    }

    const uint64_t required_bytes =
        static_cast<uint64_t>(row_pitch) * static_cast<uint64_t>(height - 1u) + row_size;
    if (required_bytes > total_size)
        return false;

    out_copy_buffer_bytes = static_cast<uint32_t>(total_size);
    return true;
}

namespace detail {

inline uint16_t read_be16(std::span<const uint8_t> bytes, std::size_t off) noexcept
{
    return static_cast<uint16_t>((static_cast<uint16_t>(bytes[off]) << 8u) |
                                 static_cast<uint16_t>(bytes[off + 1u]));
}

inline uint32_t read_be32(std::span<const uint8_t> bytes, std::size_t off) noexcept
{
    return (static_cast<uint32_t>(bytes[off]) << 24u) |
           (static_cast<uint32_t>(bytes[off + 1u]) << 16u) |
           (static_cast<uint32_t>(bytes[off + 2u]) << 8u) |
           static_cast<uint32_t>(bytes[off + 3u]);
}

inline bool inspect_single_sfnt_at(std::span<const uint8_t> file_bytes,
                                   std::size_t header_offset) noexcept
{
    if (header_offset > file_bytes.size() || file_bytes.size() - header_offset < 12u)
        return false;

    const uint32_t sfnt = read_be32(file_bytes, header_offset);
    constexpr uint32_t kTrueType = 0x00010000u;
    constexpr uint32_t kOpenType = 0x4F54544Fu; // 'OTTO'
    constexpr uint32_t kAppleTrue = 0x74727565u; // 'true'
    constexpr uint32_t kType1 = 0x74797031u; // 'typ1'
    if (sfnt != kTrueType && sfnt != kOpenType && sfnt != kAppleTrue && sfnt != kType1)
        return false;

    const uint16_t num_tables = read_be16(file_bytes, header_offset + 4u);
    if (num_tables == 0u)
        return false;

    const uint64_t dir_bytes = 12ull + static_cast<uint64_t>(num_tables) * 16ull;
    if (dir_bytes > static_cast<uint64_t>(file_bytes.size() - header_offset))
        return false;

    for (uint16_t i = 0u; i < num_tables; ++i) {
        const std::size_t rec = header_offset + 12u + static_cast<std::size_t>(i) * 16u;
        const uint64_t tbl_offset = static_cast<uint64_t>(read_be32(file_bytes, rec + 8u));
        const uint64_t tbl_length = static_cast<uint64_t>(read_be32(file_bytes, rec + 12u));
        if (tbl_offset > static_cast<uint64_t>(file_bytes.size()) ||
            tbl_length > static_cast<uint64_t>(file_bytes.size()) - tbl_offset) {
            return false;
        }
    }
    return true;
}

} // namespace detail

// Validates the outer SFNT (.ttf/.otf) or TrueType Collection (.ttc) header and
// verifies every table record's [offset, offset + length) lies within `bytes`
// before passing untrusted font bytes to stb_truetype.
inline bool inspect_sfnt_font_header(std::span<const uint8_t> bytes) noexcept
{
    if (bytes.size() < 12u || bytes.size() > kMaxFontFileBytes)
        return false;

    const uint32_t tag = detail::read_be32(bytes, 0u);
    constexpr uint32_t kTtcf = 0x74746366u; // 'ttcf'
    if (tag == kTtcf) {
        const uint16_t major = detail::read_be16(bytes, 4u);
        const uint16_t minor = detail::read_be16(bytes, 6u);
        if ((major != 1u && major != 2u) || minor != 0u)
            return false;
        const uint32_t num_fonts = detail::read_be32(bytes, 8u);
        if (num_fonts == 0u || num_fonts > 256u)
            return false;
        const uint64_t table_end = 12ull + static_cast<uint64_t>(num_fonts) * 4ull;
        if (table_end > static_cast<uint64_t>(bytes.size()))
            return false;
        for (uint32_t i = 0u; i < num_fonts; ++i) {
            const uint32_t sub_off = detail::read_be32(bytes, 12u + static_cast<std::size_t>(i) * 4u);
            if (!detail::inspect_single_sfnt_at(bytes, static_cast<std::size_t>(sub_off)))
                return false;
        }
        return true;
    }

    return detail::inspect_single_sfnt_at(bytes, 0u);
}

} // namespace vise::core
