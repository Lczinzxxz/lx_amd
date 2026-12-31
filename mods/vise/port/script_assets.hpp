#pragma once

// Where vise.ui.draw_image and vise.ui.load_font find their files.
//
// Windows VISE resolves both through resolve_overlay_asset_path over the asset roots core_dll.cpp gives the overlay:
// the scripts folder first (relative paths only), then the packages root (a package's `<id>/assets/...` file, as an
// absolute path, which is what the Luau plugin passes after it expands `@/assets/...`, or relative to the packages
// root). Both roots are compared after weakly_canonical, so `..` and symlinks can't lead out of them. This is that
// same function over the same two roots, plus the file checks Windows makes before it decodes the file.

#include <vise/overlay_asset_validation.hpp>

#include <cstdint>
#include <filesystem>
#include <string_view>
#include <system_error>
#include <vector>

namespace vise::port {

// The same roots as core_dll.cpp's overlay.set_asset_roots({scripts_dir, packages_root_for_scripts(...)}).
inline bool resolve_script_asset(const std::filesystem::path& scripts_dir, const std::filesystem::path& packages_root,
                                 std::string_view path, std::filesystem::path& out)
{
    out.clear();
    if (scripts_dir.empty())
        return false;
    std::vector<std::filesystem::path> roots;
    roots.push_back(scripts_dir);
    if (!packages_root.empty())
        roots.push_back(packages_root);
    return vise::core::resolve_overlay_asset_path(roots, path, out);
}

// Dx12ImGuiOverlay::draw_image_resolved's extension list.
inline bool script_image_file_ok(const std::filesystem::path& target)
{
    return vise::core::has_allowed_extension(target, {".png", ".jpg", ".jpeg", ".bmp", ".gif", ".tif", ".tiff"});
}

// Dx12ImGuiOverlay::load_font's checks: .ttf/.otf of 1 byte to 32 MiB.
inline bool script_font_file_ok(const std::filesystem::path& target)
{
    if (!vise::core::has_allowed_extension(target, {".ttf", ".otf"}))
        return false;
    std::error_code ec;
    const auto size = std::filesystem::file_size(target, ec);
    return !ec && vise::core::validate_font_file_size(static_cast<uint64_t>(size));
}

} // namespace vise::port
