#include <vise/offline_plugin_manager.hpp>

#include "plugin_binary.hpp"

#include <algorithm>
#include <atomic>
#include <charconv>
#include <cstdint>
#include <fstream>
#include <iterator>
#include <limits>
#include <string_view>
#include <system_error>

#ifndef _WIN32
#  include <cerrno>
#  include <signal.h>
#  include <unistd.h>
#endif

namespace vise::offline {
namespace {

constexpr auto settle_window = std::chrono::milliseconds(300);
std::atomic<uint64_t> next_generation{1};

std::u8string ascii_lower(std::u8string value)
{
    for (auto& ch : value) {
        if (ch >= u8'A' && ch <= u8'Z')
            ch = static_cast<char8_t>(ch - u8'A' + u8'a');
    }
    return value;
}

bool is_bridge(const std::filesystem::path& path)
{
    return mod_package::is_bridge_plugin_name(plugin_display_name(path));
}

std::filesystem::path normalized_path(const std::filesystem::path& path)
{
    std::error_code ec;
    auto normalized = std::filesystem::weakly_canonical(path, ec);
    return ec ? path : normalized;
}

bool same_name(const std::filesystem::path& lhs, const std::filesystem::path& rhs)
{
#ifdef _WIN32
    return ascii_lower(lhs.u8string()) == ascii_lower(rhs.u8string());
#else
    return lhs == rhs;
#endif
}

PluginLoadDiagnostic error(const std::filesystem::path& path, PluginLoadError kind,
                           vise_status_t status, std::string reason)
{
    PluginLoadDiagnostic result{};
    result.error = kind;
    result.status = status;
    result.plugin_name = plugin_display_name(path);
    result.message = "plugin '" + result.plugin_name + "': " + std::move(reason);
    return result;
}

uint32_t process_id() noexcept
{
#ifdef _WIN32
    return GetCurrentProcessId();
#else
    return static_cast<uint32_t>(getpid());
#endif
}

bool process_has_exited(uint32_t pid) noexcept
{
    if (pid == 0 || pid == process_id())
        return false;
#ifdef _WIN32
    const auto process = OpenProcess(SYNCHRONIZE, FALSE, pid);
    if (!process)
        return GetLastError() == ERROR_INVALID_PARAMETER;
    const bool exited = WaitForSingleObject(process, 0) == WAIT_OBJECT_0;
    CloseHandle(process);
    return exited;
#else
    if (pid > static_cast<uint32_t>(std::numeric_limits<pid_t>::max()))
        return false;
    return kill(static_cast<pid_t>(pid), 0) == -1 && errno == ESRCH;
#endif
}

bool stale_shadow(const std::filesystem::path& path)
{
    const auto ext = ascii_lower(path.extension().u8string());
    if (ext != u8".asi" && ext != u8".so")
        return false;
    const auto stem = path.stem();
    const auto generation_suffix = stem.stem().extension().u8string();
    if (generation_suffix.size() < 2 ||
        !std::all_of(generation_suffix.begin() + 1, generation_suffix.end(),
                     [](char8_t ch) { return ch >= u8'0' && ch <= u8'9'; })) {
        return false;
    }
    const auto pid_suffix = stem.extension().u8string();
    if (pid_suffix.size() < 2)
        return false;
    const auto* first = reinterpret_cast<const char*>(pid_suffix.data() + 1);
    const auto* last = first + pid_suffix.size() - 1;
    uint32_t pid = 0;
    const auto match = std::from_chars(first, last, pid);
    return match.ec == std::errc{} && match.ptr == last && process_has_exited(pid);
}

bool excluded_path(const std::vector<PluginManager::ExcludedPlugin>& exclusions,
                   const std::filesystem::path& path)
{
    const auto filename = plugin_display_name(path);
    return std::any_of(exclusions.begin(), exclusions.end(),
                       [&filename](const PluginManager::ExcludedPlugin& item) {
                           return mod_package::same_plugin_filename(filename, item.filename);
                       });
}

} // namespace

PluginManager::PluginManager(Core& core)
    : PluginManager(core, Options{})
{
}

PluginManager::PluginManager(Core& core, Options options)
    : core_(core), shadow_copy_(options.shadow_copy || options.watch), watch_(options.watch),
      extension_(options.extension), dispatch_mutex_(options.dispatch_mutex),
      prepare_vicehook_(std::move(options.prepare_vicehook)),
      record_load_(std::move(options.record_load)),
      vicehook_on_load_(std::move(options.vicehook_on_load)),
      vicehook_before_unload_(std::move(options.vicehook_before_unload))
{
}

PluginManager::~PluginManager()
{
    unload_all();
}

std::unique_lock<std::mutex> PluginManager::lock_dispatch() const
{
    return dispatch_mutex_ ? std::unique_lock(*dispatch_mutex_) : std::unique_lock<std::mutex>{};
}

bool PluginManager::matches_filename(const std::filesystem::path& path, std::string_view utf8)
{
#ifdef _WIN32
    const auto* begin = reinterpret_cast<const char8_t*>(utf8.data());
    return ascii_lower(path.filename().u8string()) ==
           ascii_lower(std::u8string(begin, utf8.size()));
#else
    return path.filename().native() == utf8;
#endif
}

std::optional<PluginManager::FileStamp> PluginManager::file_stamp(const std::filesystem::path& path)
{
    std::error_code ec;
    if (!std::filesystem::is_regular_file(std::filesystem::symlink_status(path, ec)) || ec)
        return std::nullopt;
    const auto size = std::filesystem::file_size(path, ec);
    if (ec)
        return std::nullopt;
    const auto mtime = std::filesystem::last_write_time(path, ec);
    if (ec)
        return std::nullopt;
    return FileStamp{size, mtime};
}

void PluginManager::warn_symlink(const std::filesystem::path& path) const
{
    const auto name = path.u8string();
    core_.log(VISE_LOG_WARN, "Skipping symlinked plugin '" +
              std::string(reinterpret_cast<const char*>(name.data()), name.size()) +
              "'. Place a regular file copy instead of a symlink.");
}

std::vector<std::filesystem::path> PluginManager::scan(const std::filesystem::path& directory,
                                                       bool include_dlls)
{
    std::vector<std::filesystem::path> links;
    std::vector<std::filesystem::path> paths;
    std::error_code ec;
    // Only inspect immediate files. Shadow copies and all other subdirectories
    // stay outside the plugin search.
    for (std::filesystem::directory_iterator it(directory, ec), end; !ec && it != end;
         it.increment(ec)) {
        std::error_code status_ec;
        const auto ext = ascii_lower(it->path().extension().u8string());
        const bool dll = include_dlls && extension_ == u8".asi" && ext == u8".dll" &&
                         !matches_filename(it->path(), "ViceHook.dll");
        if (ext != extension_ && !dll)
            continue;
        const auto status = it->symlink_status(status_ec);
        if (std::filesystem::is_symlink(status)) {
            // Avoid repeating the warning on every hot-reload poll.
            if (std::find(skipped_links_.begin(), skipped_links_.end(), it->path()) == skipped_links_.end())
                warn_symlink(it->path());
            links.push_back(it->path());
        } else if (std::filesystem::is_regular_file(status)) {
            if (!dll || detail::directly_imports_vicehook(it->path()))
                paths.push_back(it->path());
        }
    }
    skipped_links_ = std::move(links);
    std::sort(paths.begin(), paths.end());
    return paths;
}

PluginManager::LoadedPlugin* PluginManager::find_path(const std::filesystem::path& path)
{
    const auto found = std::find_if(plugins_.begin(), plugins_.end(), [&](const LoadedPlugin& plugin) {
        return same_name(plugin.path, path);
    });
    return found != plugins_.end() ? &*found : nullptr;
}

PluginManager::LoadedPlugin& PluginManager::add_plugin(
    const std::filesystem::path& path,
    std::vector<std::filesystem::path> dependency_dirs)
{
    LoadedPlugin plugin{};
    plugin.path = path;
    plugin.display_name = plugin_display_name(path);
    plugin.protected_bridge = is_bridge(path);
    plugin.dependency_dirs = std::move(dependency_dirs);
    return plugins_.emplace_back(std::move(plugin));
}

std::filesystem::path PluginManager::shadow_directory(const std::filesystem::path& plugins_dir)
{
    const auto directory = plugins_dir / ".vise-hot";
    if (std::find(cleaned_directories_.begin(), cleaned_directories_.end(), directory) !=
        cleaned_directories_.end()) {
        return directory;
    }
    cleaned_directories_.push_back(directory);
    std::error_code ec;
    if (std::filesystem::is_directory(std::filesystem::symlink_status(directory, ec))) {
        for (std::filesystem::directory_iterator it(directory, ec), end; !ec && it != end;
             it.increment(ec)) {
            std::error_code file_ec;
            if (std::filesystem::is_regular_file(it->symlink_status(file_ec)) &&
                stale_shadow(it->path())) {
                std::filesystem::remove(it->path(), file_ec);
            }
        }
    }
    return directory;
}

PluginLoadDiagnostic PluginManager::load(LoadedPlugin& plugin, bool use_shadow, bool allow_plain,
                                         const std::optional<FileStamp>& stamp)
{
    using detail::PluginBinary;
    using enum PluginLoadError;
    const auto& source = plugin.path;
    auto target = source;
    bool shadow = false;
    bool plain = false;
    if (use_shadow) {
        const auto binary = detail::inspect_plugin_binary(source);
        if (binary == PluginBinary::unreadable)
            return error(source, source_busy, VISE_ERR_UNAVAILABLE, "cannot open for shared read");
        if (binary == PluginBinary::invalid)
            return error(source, module_load_failed, VISE_ERR_UNAVAILABLE, "invalid native binary");
        plain = binary == PluginBinary::plain;
        if (plain && !allow_plain) {
            auto result = error(source, missing_required_export, VISE_ERR_NOT_FOUND,
                                "missing required export 'vise_plugin_init'");
            result.missing_export = "vise_plugin_init";
            return result;
        }

        if (!plain) {
            const auto directory = shadow_directory(source.parent_path());
            std::error_code ec;
            std::filesystem::create_directory(directory, ec);
            if (ec || !std::filesystem::is_directory(std::filesystem::symlink_status(directory, ec)))
                return error(source, module_load_failed, VISE_ERR_UNAVAILABLE,
                             "cannot use the .vise-hot shadow directory");

            do {
                const auto generation = next_generation.fetch_add(1, std::memory_order_relaxed);
                auto filename = source.stem();
                filename += "." + std::to_string(generation) + "." + std::to_string(process_id());
                filename += source.extension();
                target = directory / filename;
                ec.clear();
                std::filesystem::copy_file(source, target, std::filesystem::copy_options::none, ec);
            } while (ec == std::errc::file_exists);
            const auto discard_copy = [&target]() {
                std::error_code ignored;
                std::filesystem::remove(target, ignored);
            };
            if (ec) {
                discard_copy();
                return error(source, module_load_failed, VISE_ERR_UNAVAILABLE,
                             "could not copy to .vise-hot (" + ec.message() + ")");
            }
            if (!stamp || stamp != file_stamp(source)) {
                discard_copy();
                return error(source, source_busy, VISE_ERR_UNAVAILABLE, "file changed during copy");
            }
            if (detail::inspect_plugin_binary(target) != PluginBinary::sdk &&
                detail::inspect_plugin_binary(target) != PluginBinary::shvi) {
                discard_copy();
                return error(source, module_load_failed, VISE_ERR_UNAVAILABLE,
                             "shadow copy has an invalid header or lacks a supported plugin entry point");
            }
            shadow = true;
        }
    }

    const bool imports_hook = (prepare_vicehook_ || vicehook_before_unload_) &&
                              detail::imports_vicehook(target, source);
    const auto provider = imports_hook && prepare_vicehook_
        ? prepare_vicehook_() : ViceHookProvider::bridge;
    const bool delegated = provider == ViceHookProvider::upstream;
    std::string import_error;
#ifdef _WIN32
    // Upstream may have loaded a copy from mods/ or its reload directory.
    const bool resident = delegated && GetModuleHandleW(source.filename().c_str());
    if (delegated && !resident && !detail::imports_vicehook(target, source, &import_error))
        import_error = "could not verify ViceHook imports";
#else
    constexpr bool resident = false;
#endif
    if (resident || !import_error.empty() || provider == ViceHookProvider::unavailable) {
        if (shadow) {
            std::error_code ignored;
            std::filesystem::remove(target, ignored);
        }
        if (resident) {
            return error(source, already_resident, VISE_ERR_ALREADY_REGISTERED,
                         "already resident while upstream ViceHook.dll is active");
        }
        if (import_error.empty())
            import_error = "no compatible ViceHook.dll available for the required imports";
        return error(source, module_load_failed, VISE_ERR_UNAVAILABLE, std::move(import_error));
    }

    auto dependency_dirs = plugin.dependency_dirs;
    std::filesystem::path flat_dll_dir;
    if (dependency_dirs.empty()) {
        // Flat loads keep their pre-packages behavior: the runner root is a DLL
        // search directory on Windows and is ignored on Linux, where only
        // package dependency roots participate in the preload fallback.
        const auto parent_dir = source.parent_path().parent_path();
        if (!parent_dir.empty())
            flat_dll_dir = parent_dir;
    }
    auto module = std::make_unique<OfflineModule>(target, shadow, flat_dll_dir, dependency_dirs);
    if (!module->loaded())
        return make_load_error(*module, source);
    const auto entry = plain ? nullptr : module->own_symbol<vise_plugin_entry_fn>("vise_plugin_init");
    const auto shvi_entry =
        (!entry && !plain) ? module->own_symbol<shvi_plugin_load_fn>("shvi_plugin_load") : nullptr;
    if (!entry && !shvi_entry && (!allow_plain || shadow))
        return make_missing_export_error(*module, "vise_plugin_init", source);

    const auto shutdown = entry ? module->own_symbol<vise_plugin_shutdown_fn>("vise_plugin_shutdown")
                                : nullptr;
    const auto shvi_shutdown =
        shvi_entry ? module->own_symbol<shvi_plugin_unload_fn>("shvi_plugin_unload") : nullptr;
    auto on_load = !entry && !shvi_entry && (delegated || vicehook_on_load_)
        ? module->own_symbol<void (*)()>("ViceHookOnLoad") : nullptr;
    // Only the bridge owns VISE overlay, reload and unload callbacks.
    plugin.vicehook = !delegated && !entry && !shvi_entry &&
        (on_load || (vicehook_before_unload_ && imports_hook));
    auto candidate = std::make_unique<Generation>(core_, std::move(module));
    if (shvi_entry) {
        candidate->shvi_bridge = std::make_unique<vise::compat::ShviPluginBridge>(
            core_, plugin.display_name, source.parent_path(), shvi_entry, shvi_shutdown);
    }
    if (plugin.generation)
        retired_modules_.reserve(retired_modules_.size() + 1);

    // Native loading and export verification are complete. Serialize only the
    // session handover with tick and UI dispatch.
    const auto lock = lock_dispatch();
    if (plugin.generation) {
        plugin.generation->session.stop();
        retired_modules_.push_back(std::move(plugin.generation));
    }
    plugin.generation = std::move(candidate);
    plugin.plain = !entry && !shvi_entry;
    auto& generation = *plugin.generation;

    PluginLoadDiagnostic result{};
    result.plugin_name = plugin.display_name;
    result.plain = plugin.plain;
    if (entry && generation.session.start(entry, shutdown) != VISE_OK)
        return make_start_error(*generation.module, generation.session.start_diagnostic(), source);
    if (shvi_entry && generation.shvi_bridge->start(generation.session) != VISE_OK)
        return make_start_error(*generation.module, generation.session.start_diagnostic(), source);
    if (on_load && delegated) {
        // Upstream did not perform this load, so it cannot issue the notification.
        const auto fault = vise::core::invoke_guarded([](void* p) {
            (*static_cast<decltype(on_load)*>(p))();
        }, &on_load);
        if (fault.faulted)
            core_.log(VISE_LOG_ERROR, "ViceHookOnLoad faulted in '" + plugin.display_name + "'");
    } else if (on_load) {
        vicehook_on_load_(on_load);
    }
    result.start = generation.session.start_diagnostic();
    return result;
}

PluginLoadDiagnostic PluginManager::load_plugin(
    const std::filesystem::path& path,
    const std::vector<std::filesystem::path>& dependency_dirs, bool use_shadow)
{
    std::error_code ec;
    const auto status = std::filesystem::symlink_status(path, ec);
    if (std::filesystem::is_symlink(status))
        warn_symlink(path);
    if (ec || !std::filesystem::is_regular_file(status)) {
        return error(path, PluginLoadError::module_load_failed, VISE_ERR_UNAVAILABLE,
                     std::filesystem::is_symlink(status) ? "symbolic links are not allowed" :
                     ec ? ec.message() : "path is not a readable regular file");
    }
    const auto normalized = normalized_path(path);
    auto* plugin = find_path(normalized);
    const bool added = !plugin;
    if (!plugin) {
        for (const auto& existing : plugins_) {
            if (std::filesystem::equivalent(existing.path, normalized, ec))
                return error(path, PluginLoadError::init_failed, VISE_ERR_ALREADY_REGISTERED,
                             "already loaded");
        }
        plugin = &add_plugin(normalized, dependency_dirs);
    } else if (plugin->dependency_dirs.empty() && !dependency_dirs.empty()) {
        plugin->dependency_dirs = dependency_dirs;
    }
    if (plugin->generation)
        return error(path, PluginLoadError::init_failed, VISE_ERR_ALREADY_REGISTERED, "already loaded");

    const bool shadow = use_shadow && shadow_copy_ && !plugin->protected_bridge;
    // `use_shadow == false` is the package-native path: the file loads where it
    // lives, so no later reload may copy it into a `.vise-hot` inside the package.
    if (!use_shadow)
        plugin->restart_only = true;
    const auto stamp = shadow ? file_stamp(normalized) : std::nullopt;
    auto result = load(*plugin, shadow, true, stamp);
    if (added && result.error == PluginLoadError::already_resident) {
        plugins_.pop_back();
        return result;
    }
    if (watch_ && stamp && !result.plain) {
        observations_.insert_or_assign(normalized, Observation{
            *stamp, Clock::now(), result.error != PluginLoadError::source_busy});
    }
    return result;
}

DirectoryLoadReport PluginManager::load_directory(
    const std::filesystem::path& directory,
    const std::vector<ExcludedPlugin>& exclusions)
{
    const auto root = normalized_path(directory);
    if (shadow_copy_)
        (void)shadow_directory(root);
    if (watch_) {
        watch_directory_ = root;
        watch_exclusions_ = exclusions;
    }

    return load_flat_files(root, exclusions, false);
}

DirectoryLoadReport PluginManager::load_runner_mods(
    const std::filesystem::path& directory,
    const std::vector<ExcludedPlugin>& exclusions)
{
    return load_flat_files(normalized_path(directory), exclusions, true);
}

DirectoryLoadReport PluginManager::load_flat_files(
    const std::filesystem::path& root,
    const std::vector<ExcludedPlugin>& exclusions,
    bool secondary)
{
    DirectoryLoadReport report{};
    for (const auto& path : scan(root, !secondary && static_cast<bool>(prepare_vicehook_))) {
        const auto filename = plugin_display_name(path);
        if (secondary && std::any_of(plugins_.begin(), plugins_.end(), [&](const auto& plugin) {
                return mod_package::same_plugin_filename(plugin_display_name(plugin.path), filename);
            }))
            continue;
        const auto excluded = std::find_if(
            exclusions.begin(), exclusions.end(), [&filename](const ExcludedPlugin& item) {
                return mod_package::same_plugin_filename(filename, item.filename);
            });
        if (excluded != exclusions.end()) {
            report.excluded.push_back(*excluded);
            continue;
        }
        auto result = load_plugin(path);
        if (result.error == PluginLoadError::already_resident) {
            report.excluded.push_back({filename, "already resident while upstream ViceHook.dll is active"});
            if (watch_ && !secondary)
                watch_exclusions_.push_back(report.excluded.back());
            continue;
        }
        if (record_load_)
            record_load_(result);
        if (result.plain)
            report.plain.push_back(std::move(result.plugin_name));
        else if (result.status == VISE_OK)
            ++report.loaded;
        else
            report.failures.push_back(std::move(result));
    }
    return report;
}

PackageLoadReport PluginManager::load_package_plugins(
    const mod_package::PackageScan& scan,
    const std::filesystem::path& runner_root)
{
    PackageLoadReport report{};
    // Declared native filenames are globally unique across packages. The first
    // package in (load_order, id, relative path) order wins; a later duplicate
    // is logged and skipped instead of being loaded twice.
    std::vector<std::pair<std::string, std::string>> claimed_filenames;
    for (const auto& ref : mod_package::package_plugin_load_list(scan)) {
        const auto filename = plugin_display_name(ref.path);
        if (mod_package::is_bridge_plugin_name(filename)) {
            auto diagnostic = error(ref.path, PluginLoadError::invalid_metadata,
                                    VISE_ERR_NOT_SUPPORTED,
                                    "bridge plugins load only from the flat plugins directory");
            diagnostic.message = "package '" + ref.package_id + "' plugin '" +
                                 ref.relative_path + "': " + diagnostic.message;
            report.rejected.push_back(std::move(diagnostic));
            continue;
        }

        const auto clash = std::find_if(
            claimed_filenames.begin(), claimed_filenames.end(),
            [&filename](const std::pair<std::string, std::string>& item) {
                return mod_package::same_plugin_filename(item.first, filename);
            });
        if (clash != claimed_filenames.end()) {
            auto diagnostic = error(ref.path, PluginLoadError::module_load_failed,
                                    VISE_ERR_ALREADY_REGISTERED,
                                    "another package already declares this filename");
            diagnostic.message = "package '" + ref.package_id + "' plugin '" +
                                 ref.relative_path + "': skipped: filename '" + filename +
                                 "' is already declared by package '" + clash->second + "'";
            report.rejected.push_back(std::move(diagnostic));
            continue;
        }
        claimed_filenames.emplace_back(filename, ref.package_id);

        std::error_code existence_ec;
        const auto status = std::filesystem::symlink_status(ref.path, existence_ec);
        const bool missing = existence_ec == std::errc::no_such_file_or_directory ||
                             (!existence_ec &&
                              status.type() == std::filesystem::file_type::not_found);
        if (missing) {
            // Packages may ship optional natives; the entry and the rest of the
            // package stay loadable.
            auto diagnostic = error(ref.path, PluginLoadError::module_load_failed,
                                    VISE_ERR_NOT_FOUND,
                                    "declared native file is missing; skipped");
            diagnostic.message = "package '" + ref.package_id + "' plugin '" +
                                 ref.relative_path + "': " + diagnostic.message;
            report.rejected.push_back(std::move(diagnostic));
            continue;
        }

        std::vector<std::filesystem::path> dependency_dirs;
        if (!runner_root.empty())
            dependency_dirs.push_back(runner_root);
        const auto package_plugins_dir = ref.path.parent_path();
        if (!package_plugins_dir.empty() &&
            std::find(dependency_dirs.begin(), dependency_dirs.end(), package_plugins_dir) ==
                dependency_dirs.end()) {
            dependency_dirs.push_back(package_plugins_dir);
        }

        // Package directories are read-only: never shadow into
        // `packages/<id>/plugins/.vise-hot`. Loading in place keeps the
        // package untouched and makes package natives restart-scoped.
        auto result = load_plugin(ref.path, dependency_dirs, false);
        if (result.error == PluginLoadError::already_resident) {
            core_.log(VISE_LOG_INFO, result.message);
        } else if (result.plain) {
            report.plain.push_back(ref.package_id + "/" + ref.relative_path);
        } else if (result.status == VISE_OK) {
            ++report.loaded;
        } else {
            result.message = "package '" + ref.package_id + "' plugin '" + ref.relative_path +
                             "': " + result.message;
            report.failures.push_back(std::move(result));
        }
    }
    return report;
}

PluginLoadDiagnostic PluginManager::reload(LoadedPlugin& plugin,
                                            const std::optional<FileStamp>& stamp, bool automatic)
{
    if (plugin.protected_bridge || plugin.plain)
        return error(plugin.path, PluginLoadError::init_failed, VISE_ERR_NOT_SUPPORTED,
                     "this module is ineligible for reload");
    if (plugin.restart_only) {
        auto result = error(plugin.path, PluginLoadError::init_failed, VISE_ERR_NOT_SUPPORTED,
                            "package natives are restart-scoped and cannot be reloaded in place");
        if (!automatic)
            core_.log(VISE_LOG_INFO, "plugin '" + plugin.display_name + "' is restart-scoped");
        return result;
    }
    auto result = stamp ? load(plugin, true, false, stamp) :
                          error(plugin.path, PluginLoadError::module_load_failed, VISE_ERR_UNAVAILABLE,
                                "source is missing or is not a regular file");
    if (result.status == VISE_OK) {
        core_.log(VISE_LOG_INFO, "reloaded plugin '" + plugin.display_name + "'");
    } else if (!automatic || result.error != PluginLoadError::source_busy) {
        core_.log(VISE_LOG_WARN, "native plugin reload failed: " + result.message);
    }
    return result;
}

PluginLoadDiagnostic PluginManager::reload_plugin(const std::filesystem::path& name_or_path)
{
    std::error_code ec;
    if (std::filesystem::is_symlink(std::filesystem::symlink_status(name_or_path, ec))) {
        warn_symlink(name_or_path);
        return error(name_or_path, PluginLoadError::module_load_failed, VISE_ERR_UNAVAILABLE,
                     "symbolic links are not allowed");
    }
    auto* plugin = find_path(normalized_path(name_or_path));
    if (!plugin && !name_or_path.has_parent_path()) {
        for (auto& candidate : plugins_) {
            if (!same_name(candidate.path.filename(), name_or_path) &&
                !same_name(candidate.path.stem(), name_or_path)) {
                continue;
            }
            if (plugin) {
                plugin = nullptr;
                break;
            }
            plugin = &candidate;
        }
    }
    if (plugin) {
        const auto stamp = file_stamp(plugin->path);
        auto result = reload(*plugin, stamp, false);
        if (watch_ && stamp && !plugin->restart_only &&
            result.error != PluginLoadError::source_busy) {
            observations_.insert_or_assign(plugin->path, Observation{*stamp, Clock::now(), true});
        }
        return result;
    }
    const auto result = error(name_or_path, PluginLoadError::init_failed, VISE_ERR_NOT_FOUND,
                              "no unique plugin matches the name or path");
    core_.log(VISE_LOG_WARN, result.message);
    return result;
}

void PluginManager::reload_all_eligible()
{
    for (auto& plugin : plugins_) {
        if (!plugin.protected_bridge && !plugin.plain && !plugin.restart_only)
            (void)reload_plugin(plugin.path);
    }
}

void PluginManager::reload_vicehook()
{
    for (auto& plugin : plugins_) {
        if (!plugin.vicehook)
            continue;
        {
            const auto lock = lock_dispatch();
            if (plugin.generation && vicehook_before_unload_)
                vicehook_before_unload_(plugin.generation->module->native_handle());
            plugin.generation.reset();
        }
        const auto result = load(plugin, false, true, std::nullopt);
        if (record_load_)
            record_load_(result);
        if (result.status != VISE_OK)
            core_.log(VISE_LOG_WARN, "ViceHook plugin reload failed: " + result.message);
    }
}

void PluginManager::poll(Clock::time_point now)
{
    if (!watch_ || watch_directory_.empty())
        return;

    auto paths = scan(watch_directory_, false);
    std::erase_if(observations_, [&](const auto& observation) {
        return !std::binary_search(paths.begin(), paths.end(), observation.first);
    });
    for (const auto& path : paths) {
        // A flat file whose filename a package declares stays skipped for the
        // whole session, not just the startup scan.
        if (excluded_path(watch_exclusions_, path))
            continue;
        auto* plugin = find_path(path);
        if (is_bridge(path) || (plugin && plugin->plain))
            continue;
        const auto stamp = file_stamp(path);
        if (!stamp)
            continue;
        auto [it, inserted] = observations_.try_emplace(path, Observation{*stamp, now, false});
        auto& observed = it->second;
        if (observed.stamp != *stamp)
            observed = {*stamp, now, false};
        if (inserted || observed.attempted || now - observed.stable_since < settle_window)
            continue;

        if (!plugin) {
            const auto binary = detail::inspect_plugin_binary(path);
            if (binary == detail::PluginBinary::unreadable)
                continue;
            if (binary == detail::PluginBinary::plain) {
                observed.attempted = true;
                continue;
            }
            plugin = &add_plugin(path);
        }
        const auto result = reload(*plugin, stamp, true);
        observed.attempted = result.error != PluginLoadError::source_busy;
    }
}

void PluginManager::release_generation(std::unique_ptr<Generation> generation) noexcept
{
    if (!generation || !(generation->session.faulted() || generation->session.used_hooks()))
        return;

    // A quarantined module may have left native threads or callbacks behind,
    // and the game may still be inside a detour of a module that hooked it.
    // Retain both its code and its stopped host API for the life of the process.
    static std::atomic<Generation*> pinned{nullptr};
    auto* entry = generation.release();
    entry->pinned_next = pinned.load(std::memory_order_relaxed);
    while (!pinned.compare_exchange_weak(entry->pinned_next, entry,
                                         std::memory_order_release, std::memory_order_relaxed)) {
    }
}

void PluginManager::unload_all() noexcept
{
    {
        const auto lock = lock_dispatch();
        for (auto it = plugins_.rbegin(); it != plugins_.rend(); ++it) {
            if (it->generation) {
                if (it->vicehook && vicehook_before_unload_)
                    vicehook_before_unload_(it->generation->module->native_handle());
                it->generation->session.stop();
            }
        }
    }
    for (auto it = plugins_.rbegin(); it != plugins_.rend(); ++it) {
        if (!it->plain)
            release_generation(std::move(it->generation));
    }
    while (!retired_modules_.empty()) {
        release_generation(std::move(retired_modules_.back()));
        retired_modules_.pop_back();
    }
    while (!plugins_.empty())
        plugins_.pop_back();
    observations_.clear();
    skipped_links_.clear();
    watch_directory_.clear();
    watch_exclusions_.clear();
    cleaned_directories_.clear();
}

PluginManager::Counts PluginManager::counts() const
{
    const auto lock = lock_dispatch();
    Counts result{};
    for (const auto& plugin : plugins_) {
        if (plugin.plain)
            continue;
        if (plugin.generation && plugin.generation->session.info())
            ++result.loaded;
        else
            ++result.failed;
        if (!plugin.protected_bridge && !plugin.restart_only)
            ++result.reloadable;
    }
    return result;
}

std::size_t PluginManager::loaded_count() const
{
    return counts().loaded;
}

bool PluginManager::has_vicehook_plugins() const
{
    const auto lock = lock_dispatch();
    for (const auto& plugin : plugins_) {
        if (plugin.vicehook && plugin.generation)
            return true;
    }
    return false;
}

std::vector<std::string> PluginManager::loaded_names() const
{
    const auto lock = lock_dispatch();
    std::vector<std::string> names;
    for (const auto& plugin : plugins_) {
        if (plugin.generation && plugin.generation->session.info())
            names.push_back(plugin.display_name);
    }
    return names;
}

std::vector<std::string> PluginManager::plain_names() const
{
    const auto lock = lock_dispatch();
    std::vector<std::string> names;
    for (const auto& plugin : plugins_) {
        if (plugin.plain)
            names.push_back(plugin.display_name);
    }
    return names;
}

} // namespace vise::offline
