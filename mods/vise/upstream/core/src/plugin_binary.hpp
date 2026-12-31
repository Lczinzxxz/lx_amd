#pragma once

#include <filesystem>
#include <string>

namespace vise::offline::detail {

enum class PluginBinary { unreadable, invalid, plain, sdk, shvi };

// Inspect only the file's own exports, without running loader entry points.
PluginBinary inspect_plugin_binary(const std::filesystem::path& path);

#ifdef _WIN32
enum class ViceHookBinary { other, external, vise_bridge };

ViceHookBinary inspect_vicehook_binary(const std::filesystem::path& path);
bool directly_imports_vicehook(const std::filesystem::path& plugin);
bool exports_start_early(const std::filesystem::path& plugin);
// With upstream_error, also validate every reachable ViceHook import against
// the provider retained by the host. The first unsafe import sets the error.
bool imports_vicehook(const std::filesystem::path& plugin,
                      const std::filesystem::path& source,
                      std::string* upstream_error = nullptr);
#else
inline bool directly_imports_vicehook(const std::filesystem::path&) noexcept {
    return false;
}
inline bool imports_vicehook(const std::filesystem::path&,
                             const std::filesystem::path&) noexcept {
    return false;
}
#endif

} // namespace vise::offline::detail
