// PengVIn port: included by pengvin_vise.cpp inside its anonymous namespace.
//
// What core_dll.cpp's worker does with <root>/<profiles_dir> and <root>/<plugins_dir>, with the mod's
// install folder as the root:
// - native maps (profiles/natives.*.json): read at start, their handlers registered once the image matched;
// - native plugins (plugins/*.so): an offline PluginManager, hot reload included. Plugins that PengVIn mods
//   hand over through vise-bridge (g_children) are package natives: restart-scoped, never reloaded here.

// ---- Native maps (core_dll.cpp load_profiles_and_maps, worker_main's native map loop) ----

std::string format_hex_u64_padded(uint64_t value)
{
    static constexpr char digits[] = "0123456789ABCDEF";
    std::string out = "0x0000000000000000";
    for (std::size_t i = 0; i < 16u; ++i) {
        const unsigned shift = static_cast<unsigned>((15u - i) * 4u);
        out[2u + i] = digits[(value >> shift) & 0x0Fu];
    }
    return out;
}

bool read_native_map_file(const std::filesystem::path& path, std::string& out_contents, std::string& out_error)
{
    constexpr std::size_t max_native_map_bytes = 16u * 1024u * 1024u;

    std::error_code ec;
    if (std::filesystem::is_directory(path, ec)) {
        out_error = "native map path is a directory";
        return false;
    }

    std::ifstream stream(path, std::ios::in | std::ios::binary);
    if (!stream.is_open()) {
        out_error = "failed to open native map file";
        return false;
    }

    out_contents.clear();
    std::array<char, 4096> buffer{};
    while (stream) {
        stream.read(buffer.data(), static_cast<std::streamsize>(buffer.size()));
        const std::streamsize count = stream.gcount();
        if (count > 0) {
            const auto chunk_size = static_cast<std::size_t>(count);
            if (out_contents.size() > max_native_map_bytes - chunk_size) {
                out_error = "native map file exceeds maximum supported size";
                return false;
            }
            out_contents.append(buffer.data(), chunk_size);
        }
    }

    if (stream.bad()) {
        out_error = "failed to read native map file";
        return false;
    }

    return true;
}

// The native map half of load_profiles_and_maps. Profiles in the directory are not read: the port runs on the
// build profile compiled into it (vise_profile_1_0_2_1), the one build its code addresses are for.
std::vector<vise::core::NativeMapParseResult> load_native_maps(const std::filesystem::path& profiles_dir)
{
    std::vector<vise::core::NativeMapParseResult> maps;

    auto dir_result = vise::core::load_profiles_from_directory(profiles_dir);
    if (!dir_result.directory_available) {
        log_unfiltered(VISE_LOG_WARN, "profiles directory unavailable: '" + path_utf8(profiles_dir) + "'");
        return maps;
    }

    if (static_cast<int>(g_core_config.min_log_level) <= static_cast<int>(VISE_LOG_DEBUG)) {
        for (const auto& schema_path : dir_result.skipped_schema_paths) {
            log_unfiltered(VISE_LOG_DEBUG,
                           "skipped JSON schema file '" + path_utf8(schema_path.filename()) + "'");
        }
    }

    std::size_t native_map_files_loaded = 0u;
    std::size_t native_map_entries_loaded = 0u;

    for (const auto& map_path : dir_result.native_map_paths) {
        const std::string filename = path_utf8(map_path.filename());
        std::string raw_json;
        std::string io_error;
        if (!read_native_map_file(map_path, raw_json, io_error)) {
            log_unfiltered(VISE_LOG_WARN, "failed to load native map '" + filename + "': " + io_error);
            continue;
        }

        auto map_result = vise::core::parse_native_map_json(raw_json);
        if (map_result.error == vise::core::NativeMapError::none) {
            ++native_map_files_loaded;
            native_map_entries_loaded += map_result.entries.size();
            std::string details = "loaded native map";
            if (!map_result.build.empty())
                details += " build='" + map_result.build + "'";
            details += " entries=" + std::to_string(map_result.entries.size()) + " from '" + filename + "'";
            log_unfiltered(VISE_LOG_INFO, details);
            maps.push_back(std::move(map_result));
        } else {
            log_unfiltered(VISE_LOG_WARN, "failed to parse native map '" + filename + "': " + map_result.message);
        }
    }

    if (native_map_files_loaded > 0u) {
        log_unfiltered(VISE_LOG_INFO,
                       "native map catalog load complete: files=" + std::to_string(native_map_files_loaded) +
                           ", entries=" + std::to_string(native_map_entries_loaded));
    }
    return maps;
}

// read_pdata_directory_thunk of core_dll.cpp, on the raw PE layout (no Windows headers here).
struct PdataDirectoryContext {
    const uint8_t* image_begin = nullptr;
    uint32_t image_size = 0u;
    uint32_t exception_rva = 0u;
    uint32_t exception_size = 0u;
    bool valid = false;
};

void read_pdata_directory_thunk(void* user)
{
    auto& ctx = *static_cast<PdataDirectoryContext*>(user);
    constexpr uint32_t dos_header_size = 64u;     // IMAGE_DOS_HEADER
    constexpr uint32_t nt_headers64_size = 264u;  // IMAGE_NT_HEADERS64
    constexpr uint32_t optional_header_at = 24u;  // IMAGE_NT_HEADERS64::OptionalHeader
    constexpr uint32_t exception_entry = 3u;      // IMAGE_DIRECTORY_ENTRY_EXCEPTION
    if (!ctx.image_begin || ctx.image_size < dos_header_size)
        return;

    uint16_t e_magic = 0u;
    int32_t e_lfanew = 0;
    std::memcpy(&e_magic, ctx.image_begin, sizeof(e_magic));
    std::memcpy(&e_lfanew, ctx.image_begin + 0x3Cu, sizeof(e_lfanew));
    if (e_magic != 0x5A4Du || e_lfanew < 0)
        return;

    const auto nt_off = static_cast<uint64_t>(e_lfanew);
    if (nt_off > ctx.image_size || (ctx.image_size - nt_off) < nt_headers64_size)
        return;

    const uint8_t* nt = ctx.image_begin + nt_off;
    const uint8_t* opt = nt + optional_header_at;
    uint32_t signature = 0u;
    uint16_t size_of_optional_header = 0u;
    uint16_t magic = 0u;
    uint32_t number_of_rva_and_sizes = 0u;
    std::memcpy(&signature, nt, sizeof(signature));
    std::memcpy(&size_of_optional_header, nt + 20u, sizeof(size_of_optional_header));
    std::memcpy(&magic, opt, sizeof(magic));
    std::memcpy(&number_of_rva_and_sizes, opt + 108u, sizeof(number_of_rva_and_sizes));
    if (signature != 0x00004550u || magic != 0x20Bu)
        return;

    constexpr uint32_t min_opt_size = 112u + (exception_entry + 1u) * 8u;
    if (size_of_optional_header < min_opt_size || number_of_rva_and_sizes <= exception_entry)
        return;

    uint32_t exc_rva = 0u;
    uint32_t exc_size = 0u;
    std::memcpy(&exc_rva, opt + 112u + exception_entry * 8u, sizeof(exc_rva));
    std::memcpy(&exc_size, opt + 112u + exception_entry * 8u + 4u, sizeof(exc_size));
    if (exc_rva == 0u || exc_size < 12u || exc_rva >= ctx.image_size || exc_size > (ctx.image_size - exc_rva))
        return;

    ctx.exception_rva = exc_rva;
    ctx.exception_size = exc_size;
    ctx.valid = true;
}

struct VerifyNativeHandlerContext {
    const uint8_t* image_begin = nullptr;
    uint32_t image_size = 0u;
    uint32_t rva = 0u;
    uint64_t expected_hash = 0u;
    const void* pdata = nullptr;
    std::size_t pdata_count = 0u;
    vise::core::NativeStubResult result{};
};

void verify_native_handler_thunk(void* user)
{
    auto& ctx = *static_cast<VerifyNativeHandlerContext*>(user);
    ctx.result = vise::core::read_catalog_native_stub(
        ctx.image_begin, ctx.image_size, ctx.rva, ctx.expected_hash, ctx.pdata, ctx.pdata_count);
}

// A map handler the host already calls goes through the host like every other native (its call
// bookkeeping stays in one place); the user pointer carries the hash.
vise_status_t invoke_map_native_via_host(void* user, vise::core::NativeCallContext& ctx) noexcept
{
    return native_invoke_cb(nullptr, static_cast<uint64_t>(reinterpret_cast<uintptr_t>(user)), ctx);
}

// worker_main's native map loop, once the image matched. Each map handler is checked to start the handler
// for its hash before it is registered. Natives VISE registered itself keep their registration, as
// register_native refuses a second one.
void register_native_maps(const std::vector<vise::core::NativeMapParseResult>& native_maps, uint64_t matched_base,
                          uint32_t image_size, std::string_view matched_build)
{
    if (!g_native_registry || native_maps.empty())
        return;
    std::size_t named_natives = 0u;
    std::size_t unverified_natives = 0u;
    std::vector<std::string> skipped_samples;
    constexpr std::size_t kMaxSkippedInfoSamples = 16u;
    auto note_skipped_native = [&](const vise::core::NativeMapEntry& entry, const char* reason) {
        ++unverified_natives;
        const std::string label =
            (entry.name.empty() ? format_hex_u64_padded(entry.hash)
                                : (entry.name + " (" + format_hex_u64_padded(entry.hash) + ")")) +
            " [" + reason + "]";
        log_unfiltered(VISE_LOG_DEBUG, "native handler skipped: " + label);
        if (skipped_samples.size() < kMaxSkippedInfoSamples)
            skipped_samples.push_back(label);
    };
    // The .pdata table bounds each catalog handler to its own function.
    const void* catalog_pdata = nullptr;
    std::size_t catalog_pdata_count = 0u;
    {
        PdataDirectoryContext dir_ctx{};
        dir_ctx.image_begin = reinterpret_cast<const uint8_t*>(static_cast<uintptr_t>(matched_base));
        dir_ctx.image_size = image_size;
        const auto dir_report = vise::core::invoke_guarded(read_pdata_directory_thunk, &dir_ctx);
        if (!dir_report.faulted && dir_ctx.valid) {
            catalog_pdata = dir_ctx.image_begin + dir_ctx.exception_rva;
            catalog_pdata_count = static_cast<std::size_t>(dir_ctx.exception_size) / 12u;
        } else {
            log_unfiltered(VISE_LOG_WARN,
                           "native handler verification: no readable .pdata, catalog handlers "
                           "are checked without function bounds");
        }
    }
    for (const auto& map : native_maps) {
        if (!map.build.empty() && map.build != matched_build)
            continue;
        for (const auto& entry : map.entries) {
            if (entry.hash == 0u)
                continue;
            if (!entry.name.empty())
                g_native_map_names.emplace(entry.hash, entry.name);
            if (!entry.rva.has_value())
                continue;
            if (*entry.rva >= image_size) {
                note_skipped_native(entry, "rva out of image");
                continue;
            }
            void* handler_addr = reinterpret_cast<void*>(static_cast<uintptr_t>(matched_base + *entry.rva));
            VerifyNativeHandlerContext check{};
            check.image_begin = reinterpret_cast<const uint8_t*>(static_cast<uintptr_t>(matched_base));
            check.image_size = image_size;
            check.rva = *entry.rva;
            check.expected_hash = entry.hash;
            check.pdata = catalog_pdata;
            check.pdata_count = catalog_pdata_count;
            const bool faulted = vise::core::invoke_guarded(verify_native_handler_thunk, &check).faulted;
            if (faulted || check.result.check != vise::core::NativeStubCheck::matched) {
                if (faulted) {
                    note_skipped_native(entry, "fault reading handler");
                } else if (check.result.check == vise::core::NativeStubCheck::other_hash) {
                    const std::string reason =
                        std::string(vise::core::native_stub_check_reason(check.result.check)) +
                        ", handler has " + format_hex_u64_padded(check.result.hash);
                    note_skipped_native(entry, reason.c_str());
                } else {
                    note_skipped_native(entry, vise::core::native_stub_check_reason(check.result.check));
                }
                continue;
            }
            const bool host_calls_it = native_exists_cb(nullptr, entry.hash);
            const vise_status_t registered = host_calls_it
                ? g_native_registry->register_native(entry.hash, &invoke_map_native_via_host,
                                                     reinterpret_cast<void*>(static_cast<uintptr_t>(entry.hash)),
                                                     entry.name)
                : g_native_registry->register_native(entry.hash, &invoke_direct_title_native, handler_addr,
                                                     entry.name);
            if (registered == VISE_OK) {
                if (!host_calls_it) {
                    try {
                        g_direct_native_hashes.emplace(handler_addr, entry.hash);
                    } catch (...) {
                    }
                }
                if (!entry.name.empty())
                    ++named_natives;
            }
        }
    }
    if (named_natives > 0u || unverified_natives > 0u) {
        log_unfiltered(VISE_LOG_INFO,
                       "live native handler verification: verified=" + std::to_string(named_natives) +
                           ", skipped=" + std::to_string(unverified_natives));
        if (!skipped_samples.empty()) {
            std::string detail_line = "skipped native handlers (";
            detail_line += std::to_string(skipped_samples.size());
            if (unverified_natives > skipped_samples.size())
                detail_line += " of " + std::to_string(unverified_natives);
            detail_line += "): ";
            for (std::size_t i = 0u; i < skipped_samples.size(); ++i) {
                if (i > 0u)
                    detail_line += ", ";
                detail_line += skipped_samples[i];
            }
            log_unfiltered(VISE_LOG_INFO, detail_line);
        }
    }
}

// ---- Native plugins (core_dll.cpp's PluginManager and run_plugin_worker) ----

// Script thread, under g_dispatch_mutex: the manager is only touched from there (and from init/shutdown).
std::unique_ptr<vise::offline::PluginManager> g_plugin_manager;
// run_plugin_worker's watch_interval.
constexpr auto kPluginWatchInterval = std::chrono::milliseconds(100);
std::chrono::steady_clock::time_point g_next_plugin_poll{};
std::atomic<bool> g_plugin_watch{false};
// request_plugin_reload's queue (core_dll.cpp wait_mutex_ / plugin_reload_requests_).
std::mutex g_plugin_reload_mutex;
std::vector<std::filesystem::path> g_plugin_reload_requests; // g_plugin_reload_mutex
bool g_plugin_reload_open = false;                             // g_plugin_reload_mutex: upstream's VISE_CORE_ACTIVE
std::atomic<bool> g_plugin_reload_queued{false};
// publish_plugin_counts: the directory plugins' share of the status counts.
std::atomic<uint32_t> g_dir_loaded_plugins{0u};
std::atomic<uint32_t> g_dir_failed_plugins{0u};
std::atomic<uint32_t> g_reloadable_plugins{0u};
#ifdef _WIN32
struct EarlyStartedPlugin {
    std::filesystem::path path;
    std::string filename;
    HMODULE module = nullptr;
};
std::vector<EarlyStartedPlugin> g_early_started_plugins;

bool is_builtin_compat_shim_name(std::string_view filename) noexcept
{
    static constexpr std::string_view kShims[] = {
        "vise-vfs.asi",
        "vise-textures.asi",
        "vise-menu.asi",
        "vise-luau.asi",
        "vise-console.asi",
    };
    for (const auto shim : kShims) {
        if (vise::mod_package::same_plugin_filename(filename, shim))
            return true;
    }
    return false;
}

std::vector<vise::offline::ExcludedPlugin> builtin_compat_exclusions()
{
    return {
        {"vise-vfs.asi", "built into vise.dll"},
        {"vise-textures.asi", "built into vise.dll"},
        {"vise-menu.asi", "built into vise.dll"},
        {"vise-luau.asi", "built into vise.dll"},
        {"vise-console.asi", "built into vise.dll"},
    };
}

// Calls the optional ABI 1.11 `vise_plugin_start_early` export on Windows `.asi` plugins before
// built-in vise-textures/vise-vfs/vise-luau scan (e.g. ViceGarageBoats writing early `.dgtex` files
// or registering early hooks). Keeps the module loaded so `load_native_plugins` binds `vise_plugin_init`
// onto the exact same module instance.
void start_early_native_plugins(const std::filesystem::path& primary_dir,
                                const std::filesystem::path& secondary_dir,
                                const pengvin_host_api_t* host)
{
    ::on_module_loaded = &show_title_regions;
    if (!host || !host_image_matched(host))
        return;
    struct EarlyCall {
        vise_plugin_start_early_fn start = nullptr;
        vise_target_image_info_v1 image{};
    };
    std::vector<std::filesystem::path> dirs;
    if (!primary_dir.empty())
        dirs.push_back(primary_dir);
    if (!secondary_dir.empty()) {
        std::error_code eq_ec;
        if (primary_dir.empty() || !std::filesystem::equivalent(primary_dir, secondary_dir, eq_ec))
            dirs.push_back(secondary_dir);
    }

    for (const auto& dir : dirs) {
        std::error_code ec;
        if (!std::filesystem::is_directory(dir, ec) || ec)
            continue;
        std::vector<std::filesystem::path> candidates;
        for (std::filesystem::directory_iterator it(dir, ec), end; !ec && it != end; it.increment(ec)) {
            const auto& path = it->path();
            std::error_code st_ec;
            if (_wcsicmp(path.extension().c_str(), L".asi") != 0 ||
                !std::filesystem::is_regular_file(it->symlink_status(st_ec)) || st_ec) {
                continue;
            }
            const std::string name = path_utf8(path.filename());
            if (is_builtin_compat_shim_name(name))
                continue;
            if (std::any_of(g_early_started_plugins.begin(), g_early_started_plugins.end(),
                            [&](const EarlyStartedPlugin& prev) {
                                return vise::mod_package::same_plugin_filename(prev.filename, name);
                            })) {
                continue;
            }
            if (!vise::offline::detail::exports_start_early(path) ||
                vise::offline::detail::imports_vicehook(path, path)) {
                continue;
            }
            candidates.push_back(path);
        }
        std::sort(candidates.begin(), candidates.end());
        for (const auto& path : candidates) {
            const std::string name = path_utf8(path.filename());
            const HMODULE module = ::LoadLibraryExW(path.c_str(), nullptr, LOAD_WITH_ALTERED_SEARCH_PATH);
            show_title_regions(module);
            if (!module)
                continue; // normal load logs the detailed failure
            EarlyCall call{};
            call.start = reinterpret_cast<vise_plugin_start_early_fn>(
                ::GetProcAddress(module, "vise_plugin_start_early"));
            if (!call.start) {
                ::FreeLibrary(module);
                continue;
            }
            static constexpr char kBuild[] = "1.0.2.1";
            call.image.size = sizeof(call.image);
            call.image.coff_timestamp = host->title_timestamp;
            call.image.base_address = host->title_base;
            call.image.image_size = host->title_image_size;
            call.image.build = {kBuild, sizeof(kBuild) - 1u};
            const auto fault = vise::core::invoke_guarded(
                [](void* user) {
                    const auto& c = *static_cast<const EarlyCall*>(user);
                    c.start(&c.image);
                },
                &call);
            if (fault.faulted) {
                char buf[256]{};
                vise::core::format_fault_report_into(fault, buf, sizeof(buf));
                log_unfiltered(VISE_LOG_ERROR,
                               "vise_plugin_start_early of '" + name + "' faulted: " + buf);
            } else {
                log_unfiltered(VISE_LOG_INFO, "plugin '" + name + "' started before the game");
            }
            g_early_started_plugins.push_back({path, name, module});
        }
    }
}
#endif

void publish_plugin_counts(vise::offline::PluginManager::Counts counts) noexcept
{
    g_dir_loaded_plugins.store(static_cast<uint32_t>(counts.loaded), std::memory_order_relaxed);
    g_dir_failed_plugins.store(static_cast<uint32_t>(counts.failed), std::memory_order_relaxed);
    g_reloadable_plugins.store(static_cast<uint32_t>(counts.reloadable), std::memory_order_relaxed);
}

// The plugins folders other PengVIn mods registered (vise:register_natives). Loaded in place, so a plugin finds
// the files beside it, and never reloaded, like the plugins of a VISE package.
std::mutex g_native_folders_mutex;
std::vector<vise::port::PluginFolder> g_native_folders;         // g_native_folders_mutex: every folder registered
std::size_t g_native_folders_loaded = 0u;           // g_native_folders_mutex
std::atomic<bool> g_native_folders_pending{false};
vise::port::LoadedPluginFiles g_native_folder_files;  // script thread

// Script thread, caller holds g_dispatch_mutex.
void load_native_folders() noexcept
{
    if (!g_native_folders_pending.load(std::memory_order_acquire) || !g_plugin_manager || !g_core)
        return;
    try {
        std::vector<vise::port::PluginFolder> folders;
        {
            std::scoped_lock lock(g_native_folders_mutex);
            folders.assign(g_native_folders.begin() + static_cast<std::ptrdiff_t>(g_native_folders_loaded),
                           g_native_folders.end());
            g_native_folders_loaded = g_native_folders.size();
            g_native_folders_pending.store(false, std::memory_order_release);
        }
        vise::port::mods_first(folders);
        for (const auto& folder : folders) {
            for (const auto& file : vise::port::plugin_files(folder.dir)) {
                const std::string label = "'" + path_utf8(file.filename()) + "' of " +
                                          (folder.own ? folder.name : "mod '" + folder.name + "'");
                if (g_native_folder_files.skip(folder, file)) {
                    log_unfiltered(VISE_LOG_WARN, "plugin " + label + " is not loaded: an installed mod has it already");
                    continue;
                }
                const auto result = g_plugin_manager->load_plugin(
                    file, {folder.dir, std::filesystem::path(g_data_dir)}, false);
                if (result.status == VISE_OK) {
                    g_native_folder_files.add(file);
                    log_unfiltered(VISE_LOG_INFO, "loaded plugin " + label);
                } else
                    log_unfiltered(VISE_LOG_ERROR, "plugin " + label + ": " + result.message);
            }
        }
        publish_plugin_counts(g_plugin_manager->counts());
    } catch (...) {
        log_unfiltered(VISE_LOG_ERROR, "loading the plugins of another mod failed");
    }
}

// Caller holds g_dispatch_mutex. As the worker after the image matched: load plugins_dir, then serve reloads.
std::size_t load_native_plugins(const std::filesystem::path& plugins_dir,
                                const std::filesystem::path& secondary_dir = {})
{
    if (!g_core)
        return 0u;
    vise::offline::PluginManager::Options options{};
    options.watch = g_core_config.enable_plugin_watch;
#ifdef _WIN32
    options.extension = u8".asi";
    options.prepare_vicehook = []() {
        return vise::port::vicehook::is_live()
            ? vise::offline::PluginManager::ViceHookProvider::bridge
            : vise::offline::PluginManager::ViceHookProvider::unavailable;
    };
    options.record_load = [](const vise::offline::PluginLoadDiagnostic& diag) {
        if (!diag.plugin_name.empty()) {
            const uint32_t err = diag.status == VISE_OK ? 0u : 1114u;
            vise::port::vicehook::record_external_plugin(diag.plugin_name, err);
        }
    };
    options.vicehook_on_load = [](void (*fn)()) {
        vise::port::vicehook::notify_external_on_load(fn);
    };
    options.vicehook_before_unload = [](void* module) {
        vise::port::vicehook::notify_external_before_unload(module);
    };
#else
    options.extension = u8".so";
#endif
    g_plugin_manager = std::make_unique<vise::offline::PluginManager>(*g_core, std::move(options));
    auto& manager = *g_plugin_manager;

    std::vector<vise::offline::ExcludedPlugin> exclusions;
    std::size_t total_loaded = 0u;
    std::size_t total_failed = 0u;
    std::size_t total_plain = 0u;

#ifdef _WIN32
    exclusions = builtin_compat_exclusions();
    // Plugins that ran `vise_plugin_start_early` must load in-place (no shadow copy) so
    // `vise_plugin_init` binds onto the already-loaded HMODULE.
    for (const auto& early : g_early_started_plugins) {
        exclusions.push_back({early.filename, "loaded in place after vise_plugin_start_early"});
        const auto diag = manager.load_plugin(early.path, {}, false);
        if (diag.plain) {
            ++total_plain;
            log_unfiltered(VISE_LOG_INFO,
                           "loaded plain ASI '" + diag.plugin_name +
                               "' (no vise_plugin_init, so VISE keeps it loaded but does not call it)");
        } else if (diag.status == VISE_OK) {
            ++total_loaded;
        } else {
            ++total_failed;
            log_unfiltered(VISE_LOG_ERROR, diag.message);
        }
    }
#endif

    std::error_code plugins_ec;
    if (!std::filesystem::is_directory(plugins_dir, plugins_ec) || plugins_ec)
        log_unfiltered(VISE_LOG_WARN, "plugins directory unavailable: '" + path_utf8(plugins_dir) + "'");

    const auto report = manager.load_directory(plugins_dir, exclusions);
    total_loaded += report.loaded;
    total_failed += report.failures.size();
    total_plain += report.plain.size();
    for (const auto& plain_name : report.plain) {
        log_unfiltered(VISE_LOG_INFO,
                       "loaded plain ASI '" + plain_name +
                           "' (no vise_plugin_init, so VISE keeps it loaded but does not call it)");
    }
    for (const auto& failure : report.failures)
        log_unfiltered(VISE_LOG_ERROR, failure.message);

    if (!secondary_dir.empty()) {
        std::error_code sec_ec;
        const bool same = std::filesystem::equivalent(plugins_dir, secondary_dir, sec_ec) && !sec_ec;
        if (!same && std::filesystem::is_directory(secondary_dir, sec_ec) && !sec_ec) {
            const auto sec_report = manager.load_runner_mods(secondary_dir, exclusions);
            total_loaded += sec_report.loaded;
            total_failed += sec_report.failures.size();
            total_plain += sec_report.plain.size();
            for (const auto& plain_name : sec_report.plain) {
                log_unfiltered(VISE_LOG_INFO,
                               "loaded plain ASI '" + plain_name +
                                   "' (no vise_plugin_init, so VISE keeps it loaded but does not call it)");
            }
            for (const auto& failure : sec_report.failures)
                log_unfiltered(VISE_LOG_ERROR, failure.message);
        }
    }

    // The plugins of VISE packages (packages/<id>/vise.mod.json), as core_dll.cpp loads them after the flat ones.
    if (!g_data_dir.empty()) {
        const auto scan = vise::mod_package::scan_packages(vise::mod_package::packages_in(std::filesystem::path(g_data_dir)));
        const auto packages = manager.load_package_plugins(scan, std::filesystem::path(g_data_dir));
        for (const auto& rejected : packages.rejected)
            log_unfiltered(VISE_LOG_WARN, rejected.message);
        for (const auto& failure : packages.failures)
            log_unfiltered(VISE_LOG_ERROR, failure.message);
        if (packages.loaded != 0u || !packages.failures.empty()) {
            log_unfiltered(VISE_LOG_INFO, "package plugins: loaded=" + std::to_string(packages.loaded) +
                                              ", failed=" + std::to_string(packages.failures.size()));
        }
    }

    for (const auto& plugin_name : manager.loaded_names())
        log_unfiltered(VISE_LOG_INFO, "loaded plugin '" + plugin_name + "'");
    log_unfiltered(VISE_LOG_INFO,
                   "plugin directory load complete: loaded=" + std::to_string(total_loaded) +
                       ", failed=" + std::to_string(total_failed) +
                       ", plain=" + std::to_string(total_plain));

    publish_plugin_counts(manager.counts());
    g_next_plugin_poll = std::chrono::steady_clock::now() + kPluginWatchInterval;
    g_plugin_watch.store(g_core_config.enable_plugin_watch, std::memory_order_relaxed);
    std::scoped_lock lock(g_plugin_reload_mutex);
    g_plugin_reload_requests.clear();
    g_plugin_reload_open = true;
    return total_loaded + total_plain;
}

// core_dll.cpp request_plugin_reload: queues; the next tick serves it. Null reloads every eligible plugin.
int request_plugin_reload(const char* name_or_path)
{
    auto path = name_or_path ? std::filesystem::path(std::string(name_or_path)) : std::filesystem::path{};
    {
        std::scoped_lock lock(g_plugin_reload_mutex);
        if (!g_plugin_reload_open)
            return 0;
        if (std::find(g_plugin_reload_requests.begin(), g_plugin_reload_requests.end(), path) !=
            g_plugin_reload_requests.end()) {
            return 1;
        }
        if (g_plugin_reload_requests.size() >= 32u)
            return 0;
        g_plugin_reload_requests.push_back(std::move(path));
    }
    g_plugin_reload_queued.store(true, std::memory_order_release);
    return 1;
}

// A request naming a plugin a PengVIn mod handed over: package natives are restart-scoped
// (PluginManager::reload for a restart_only plugin, which logs this line for an explicit request).
bool reload_names_package_plugin(const std::filesystem::path& request)
{
    if (request.has_parent_path())
        return false;
    std::string name;
    {
        std::scoped_lock lock(g_children_mutex);
        for (const auto& child : g_children) {
            if (child && child->name == path_utf8(request)) {
                name = child->name;
                break;
            }
        }
    }
    if (name.empty())
        return false;
    g_core->log(VISE_LOG_INFO, "plugin '" + name + "' is restart-scoped");
    return true;
}

// Script thread, caller holds g_dispatch_mutex: run_plugin_worker's loop body without its ticks. Costs two
// atomic loads unless enable_plugin_watch is on or a reload is queued.
void serve_native_plugins(std::chrono::steady_clock::time_point now) noexcept
{
    const bool queued = g_plugin_reload_queued.load(std::memory_order_acquire);
    const bool poll_due = g_plugin_watch.load(std::memory_order_relaxed) && now >= g_next_plugin_poll;
    if ((!queued && !poll_due) || !g_plugin_manager || !g_core)
        return;
    try {
        std::vector<std::filesystem::path> requests;
        if (queued) {
            std::scoped_lock lock(g_plugin_reload_mutex);
            requests.swap(g_plugin_reload_requests);
            g_plugin_reload_queued.store(false, std::memory_order_release);
        }
        auto& manager = *g_plugin_manager;
        for (const auto& request : requests) {
            if (request.empty())
                manager.reload_all_eligible();
            else if (!reload_names_package_plugin(request))
                (void)manager.reload_plugin(request);
        }
        if (poll_due) {
            manager.poll(now);
            g_next_plugin_poll = now + kPluginWatchInterval;
        }
        publish_plugin_counts(manager.counts());
    } catch (...) {
        log_unfiltered(VISE_LOG_ERROR, "native plugin reload failed");
    }
}

// Before the core goes: as the worker leaving its loop, then the manager's unload_all.
void unload_native_plugins() noexcept
{
    {
        std::scoped_lock lock(g_plugin_reload_mutex);
        g_plugin_reload_open = false;
        g_plugin_reload_requests.clear();
    }
    g_plugin_reload_queued.store(false, std::memory_order_release);
    g_plugin_watch.store(false, std::memory_order_relaxed);
    if (g_plugin_manager) {
        std::scoped_lock dispatch_lock(g_dispatch_mutex);
        ::OfflineModule::keep_loaded.store(true, std::memory_order_release);
        g_plugin_manager->unload_all();
        g_plugin_manager.reset();
    }
#ifdef _WIN32
    for (auto it = g_early_started_plugins.rbegin(); it != g_early_started_plugins.rend(); ++it) {
        // Stays loaded, as OfflineModule::keep_loaded has it.
        it->module = nullptr;
    }
    g_early_started_plugins.clear();
#endif
    {
        std::scoped_lock lock(g_native_folders_mutex);
        g_native_folders.clear();
        g_native_folders_loaded = 0u;
        g_native_folders_pending.store(false, std::memory_order_release);
    }
    publish_plugin_counts({});
}
