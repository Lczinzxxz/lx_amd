#pragma once

#include <cstddef>
#include <filesystem>
#include <map>
#include <optional>
#include <string>
#include <string_view>

namespace vise::luau {

// The content version of one require()d module: the hash read last poll, or nothing
// when the module was missing/unreadable then.
using ModuleVersion = std::optional<std::size_t>;
using ModuleVersions = std::map<std::string, ModuleVersion>;

inline constexpr std::size_t default_max_scripts = 64u;
inline constexpr std::size_t min_max_scripts = 1u;
inline constexpr std::size_t upper_max_scripts = 256u;

inline constexpr std::size_t default_max_source_bytes = 256u * 1024u;
inline constexpr std::size_t min_max_source_bytes = 4u * 1024u;
inline constexpr std::size_t upper_max_source_bytes = 1024u * 1024u;

inline constexpr std::size_t default_max_storage_bytes = 64u * 1024u;
inline constexpr std::size_t min_max_storage_bytes = 4u * 1024u;
inline constexpr std::size_t upper_max_storage_bytes = 1024u * 1024u;

// The memory one script's Luau VM may use (Luau's object pages, not only live
// data). The upper bound keeps a runaway script from taking much of the game's
// memory: with the most scripts allowed (256) it is still at most 8 GiB in all.
inline constexpr std::size_t default_max_memory_bytes = 16u * 1024u * 1024u;
inline constexpr std::size_t min_max_memory_bytes = 8u * 1024u * 1024u;
inline constexpr std::size_t upper_max_memory_bytes = 32u * 1024u * 1024u;

inline constexpr std::size_t max_module_name_bytes = 128u;
inline constexpr std::size_t max_module_segment_bytes = 64u;
inline constexpr std::size_t max_module_depth = 4u;
inline constexpr std::size_t max_require_depth = 16u;

struct LuauLimits {
    std::size_t max_scripts = default_max_scripts;
    std::size_t max_source_bytes = default_max_source_bytes;
    std::size_t max_storage_bytes = default_max_storage_bytes;
    std::size_t max_memory_bytes = default_max_memory_bytes;

    bool operator==(const LuauLimits&) const = default;
};

// Clamps all configurable limits into safe [min, upper] bounds so misconfiguration cannot OOM.
LuauLimits clamp_luau_limits(LuauLimits limits) noexcept;

struct LuauConfig {
    LuauLimits limits;
    std::string mods_key; // Empty leaves the shared UI kit's default in place.
};

// Limits accept top-level, [vise] and [luau] entries. Only [luau] accepts mods_key.
// Ignore malformed values and clamp out-of-range limits.
LuauConfig parse_luau_config_from_ini(std::string_view ini_text) noexcept;

// Loads optional Luau settings from `<scripts_dir>/../vise.ini` (standard VISE layout)
// or `<scripts_dir>/vise.ini` (fallback for isolated script directories).
// An explicit host root takes precedence for mods_key only, not script limits.
LuauConfig load_luau_config_for_scripts_dir(
    const std::filesystem::path& scripts_dir, const std::filesystem::path& root = {}) noexcept;

// Validates a sandboxed Luau require() module name (e.g. "math_helpers" or "math/vec")
// and resolves it strictly inside `<scripts_dir>/lib/<module_name>.luau`.
// Rejects path traversal (`..`, leading/trailing `/`, `\`, `:`, NUL, leading/trailing `.`),
// Windows reserved device names, and symlinks anywhere along the resolved path.
std::optional<std::filesystem::path> resolve_module_path(
    const std::filesystem::path& scripts_dir, std::string_view module_name) noexcept;

// Resolves a package-local module (`require("@/core")` -> `core`) strictly inside
// `<package_root>/scripts/lib/<module_name>.luau`, with the same name and symlink rules
// as resolve_module_path. Package roots are validated the same way as `scripts_dir`.
std::optional<std::filesystem::path> resolve_package_module_path(
    const std::filesystem::path& package_root, std::string_view module_name) noexcept;

} // namespace vise::luau
