#pragma once

#include <vise/compat/shvi_bridge.hpp>
#include <vise/mod_package.hpp>
#include <vise/offline_plugin.hpp>

#include <chrono>
#include <filesystem>
#include <functional>
#include <map>
#include <memory>
#include <mutex>
#include <optional>
#include <string>
#include <string_view>
#include <utility>
#include <vector>

namespace vise::offline {

// The host worker owns the manager. If the host dispatches on other threads,
// pass the mutex held around all Core tick and UI dispatch. Reload calls belong
// on the worker, outside plugin callbacks.
class PluginManager {
public:
    using Clock = std::chrono::steady_clock;

    enum class ViceHookProvider { bridge, upstream, unavailable };

    struct Options {
        bool shadow_copy = false;
        bool watch = false;
        std::u8string_view extension = u8".asi";
        std::mutex* dispatch_mutex = nullptr;
        // Called for ViceHook importers after staging, before LoadLibrary.
        std::function<ViceHookProvider()> prepare_vicehook = {};
        std::function<void(const PluginLoadDiagnostic&)> record_load = {};
        std::function<void(void (*)())> vicehook_on_load = {};
        std::function<void(void*)> vicehook_before_unload = {};
    };

    struct ExcludedPlugin {
        std::string filename;
        std::string reason;
    };

    struct DirectoryLoadReport {
        std::size_t loaded = 0;
        std::vector<PluginLoadDiagnostic> failures;
        std::vector<std::string> plain;
        // Files provided by a package or already resident in the process.
        std::vector<ExcludedPlugin> excluded;
    };

    struct PackageLoadReport {
        std::size_t loaded = 0;
        std::vector<PluginLoadDiagnostic> failures;
        std::vector<std::string> plain;
        // Defensive rejections (a manifest-level bridge name is normally
        // rejected before it reaches the manager).
        std::vector<PluginLoadDiagnostic> rejected;
    };

    explicit PluginManager(Core& core);
    PluginManager(Core& core, Options options);
    ~PluginManager();

    PluginManager(const PluginManager&) = delete;
    PluginManager& operator=(const PluginManager&) = delete;

    PluginLoadDiagnostic load_plugin(
        const std::filesystem::path& path,
        const std::vector<std::filesystem::path>& dependency_dirs = {},
        bool use_shadow = true);
    // Secondary native-runner ASIs never replace the main watch directory.
    DirectoryLoadReport load_runner_mods(const std::filesystem::path& directory,
                                         const std::vector<ExcludedPlugin>& exclusions);
    DirectoryLoadReport load_directory(
        const std::filesystem::path& directory,
        const std::vector<ExcludedPlugin>& exclusions = {});
    // Loads the native files declared by active packages, after the flat
    // directory scan, ordered by (load_order, package id, relative path).
    // `runner_root` and each package plugin directory are dependency-search
    // roots for the module. Package natives always load in place: the manager
    // never creates a shadow copy inside a package (packages are read-only),
    // so package natives are not watched and reload stays restart-scoped.
    // A missing declared file is skipped with one rejection rather than
    // failing the package.
    PackageLoadReport load_package_plugins(const mod_package::PackageScan& scan,
                                           const std::filesystem::path& runner_root);
    PluginLoadDiagnostic reload_plugin(const std::filesystem::path& name_or_path);
    void reload_all_eligible();
    void reload_vicehook();
    void poll(Clock::time_point now = Clock::now());
    void unload_all() noexcept;

    struct Counts {
        std::size_t loaded = 0;
        std::size_t failed = 0;
        std::size_t reloadable = 0;
    };
    Counts counts() const;
    std::size_t loaded_count() const;
    bool has_vicehook_plugins() const;
    std::vector<std::string> plain_names() const;
    std::vector<std::string> loaded_names() const;

    template <typename Function>
    Function find_loaded_symbol(const char* name, std::string_view plugin_name = {}) const
    {
        const auto lock = lock_dispatch();
        for (const auto& plugin : plugins_) {
            if (plugin.plain || !plugin.generation ||
                (!plugin_name.empty() && !matches_filename(plugin.path, plugin_name))) {
                continue;
            }
            const auto& generation = *plugin.generation;
            if (!generation.session.info())
                continue;
            if (auto sym = generation.module->own_symbol<Function>(name))
                return sym;
        }
        return nullptr;
    }

private:
    struct Generation {
        Generation(Core& core, std::unique_ptr<OfflineModule> lib) noexcept
            : module(std::move(lib)), session(core) {}

        // Keep the module and any compat bridge alive until session stops.
        std::unique_ptr<OfflineModule> module;
        std::unique_ptr<vise::compat::ShviPluginBridge> shvi_bridge;
        Core::Plugin session;
        Generation* pinned_next = nullptr;
    };

    struct LoadedPlugin {
        std::filesystem::path path;
        std::string display_name;
        bool protected_bridge = false;
        bool plain = false;
        bool vicehook = false;
        // Loaded in place without a shadow copy (package natives): an explicit
        // or automatic reload must never write `.vise-hot` into the package.
        bool restart_only = false;
        std::vector<std::filesystem::path> dependency_dirs;
        std::unique_ptr<Generation> generation;
    };

    struct FileStamp {
        uintmax_t size = 0;
        std::filesystem::file_time_type mtime{};
        bool operator==(const FileStamp&) const = default;
    };

    struct Observation {
        FileStamp stamp;
        Clock::time_point stable_since{};
        bool attempted = false;
    };

    static std::optional<FileStamp> file_stamp(const std::filesystem::path& path);
    static bool matches_filename(const std::filesystem::path& path, std::string_view utf8);
    static void release_generation(std::unique_ptr<Generation> generation) noexcept;
    std::unique_lock<std::mutex> lock_dispatch() const;
    void warn_symlink(const std::filesystem::path& path) const;
    std::vector<std::filesystem::path> scan(const std::filesystem::path& directory, bool include_dlls);
    DirectoryLoadReport load_flat_files(const std::filesystem::path& directory,
                                        const std::vector<ExcludedPlugin>& exclusions,
                                        bool secondary);
    std::vector<std::filesystem::path> skipped_links_;
    LoadedPlugin* find_path(const std::filesystem::path& path);
    PluginLoadDiagnostic load(LoadedPlugin& plugin, bool reload, bool allow_plain,
                              const std::optional<FileStamp>& stamp);
    PluginLoadDiagnostic reload(LoadedPlugin& plugin, const std::optional<FileStamp>& stamp,
                                bool automatic);
    LoadedPlugin& add_plugin(const std::filesystem::path& path,
                             std::vector<std::filesystem::path> dependency_dirs = {});
    std::filesystem::path shadow_directory(const std::filesystem::path& path);

    Core& core_;
    const bool shadow_copy_;
    const bool watch_;
    const std::u8string extension_;
    std::mutex* const dispatch_mutex_;
    const decltype(Options::prepare_vicehook) prepare_vicehook_;
    const decltype(Options::record_load) record_load_;
    const decltype(Options::vicehook_on_load) vicehook_on_load_;
    const decltype(Options::vicehook_before_unload) vicehook_before_unload_;
    std::filesystem::path watch_directory_;
    // Flat filenames a package provides; the watcher must keep skipping them.
    std::vector<ExcludedPlugin> watch_exclusions_;
    std::vector<std::filesystem::path> cleaned_directories_;
    std::vector<LoadedPlugin> plugins_;
    std::vector<std::unique_ptr<Generation>> retired_modules_;
    std::map<std::filesystem::path, Observation> observations_;
};

using DirectoryLoadReport = PluginManager::DirectoryLoadReport;
using PackageLoadReport = PluginManager::PackageLoadReport;
using ExcludedPlugin = PluginManager::ExcludedPlugin;

} // namespace vise::offline
