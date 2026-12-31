#include "../../scarlett_image.hpp"
#include "attach_retry.hpp"
#include "fidevice_hook.hpp"
#include "runtime_shutdown.hpp"
#include "stream_hook.hpp"
#include "stream_index.hpp"
#include "table_merge.hpp"
#include "vfs_config.hpp"
#include "vfs_index.hpp"
#include "xml_patch_store.hpp"
#include "xml_preset_registry.hpp"

#include <vise.hpp>
#include <vise/mod_package.hpp>
#include <vise_startup_vfs.h>
#include <vise_vfs_anim.h>

static vise_vfs::AnimStreamCatalog g_anim_catalog{};

namespace {

uint64_t VISE_CALL vfs_anim_catalog_generation(void) {
    return g_anim_catalog.generation();
}

size_t VISE_CALL vfs_anim_catalog_copy_json(char* out_buf, size_t out_cap) {
    return g_anim_catalog.copy_snapshot_json(out_buf, out_cap);
}

} // namespace

static const vise_vfs_anim_catalog_v1 g_anim_catalog_abi = {
    sizeof(vise_vfs_anim_catalog_v1),
    VISE_VFS_ANIM_CATALOG_ABI_MAJOR,
    VISE_VFS_ANIM_CATALOG_ABI_MINOR,
    &vfs_anim_catalog_generation,
    &vfs_anim_catalog_copy_json,
};

extern "C" VISE_PLUGIN_EXPORT const vise_vfs_anim_catalog_v1* VISE_CALL vise_vfs_get_anim_catalog_v1(void) {
    return &g_anim_catalog_abi;
}

#if defined(_WIN32) && !defined(PENGVIN_NATIVE)
#  ifndef WIN32_LEAN_AND_MEAN
#    define WIN32_LEAN_AND_MEAN
#  endif
#  ifndef NOMINMAX
#    define NOMINMAX
#  endif
#  include <Windows.h>
#  include "native_probe_1021.hpp"
#  include <fstream>
#else
#  include "vfs_platform.hpp" // PengVIn port
#endif

#include <algorithm>
#include <atomic>
#include <chrono>
#include <cstddef>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <filesystem>
#include <fstream>
#include <map>
#include <memory>
#include <mutex>
#include <string>
#include <string_view>
#include <utility>
#include <thread>
#include <unordered_set>
#include <vector>

namespace {

// Optional vise-menu.asi C11 extension ABI v1.0 (matches sdk/examples/custom_menu_plugin.cpp)
constexpr uint16_t kMenuExtAbiMajor = 1u;

using vise_menu_ext_handle_t = uint64_t;
using vise_menu_action_fn = void (VISE_CALL *)(void* user);
using vise_menu_toggle_fn = void (VISE_CALL *)(void* user, int32_t enabled);

struct vise_menu_ext_v1 {
    uint32_t size;
    uint16_t abi_major;
    uint16_t abi_minor;

    vise_status_t (VISE_CALL *register_submenu)(
        const char* page_id,
        const char* title,
        const char* description,
        vise_menu_ext_handle_t* out_handle);

    vise_status_t (VISE_CALL *unregister_submenu)(
        vise_menu_ext_handle_t handle);

    vise_status_t (VISE_CALL *register_action)(
        const char* page_id,
        const char* label,
        const char* description,
        vise_menu_action_fn fn,
        void* user,
        vise_menu_ext_handle_t* out_handle);

    vise_status_t (VISE_CALL *register_toggle)(
        const char* page_id,
        const char* label,
        const char* description,
        int32_t initial_value,
        vise_menu_toggle_fn fn,
        void* user,
        vise_menu_ext_handle_t* out_handle);

    vise_status_t (VISE_CALL *unregister_item)(
        vise_menu_ext_handle_t handle);

    vise_status_t (VISE_CALL *set_toggle_state)(
        vise_menu_ext_handle_t handle,
        int32_t enabled);
};

using vise_menu_get_ext_v1_fn = const vise_menu_ext_v1* (VISE_CALL *)(void);

bool menu_ext_compatible(const vise_menu_ext_v1* ext) noexcept {
    return ext != nullptr &&
           ext->size >= sizeof(vise_menu_ext_v1) &&
           ext->abi_major == kMenuExtAbiMajor;
}

constexpr const char* kMenuPageId = "vise_vfs";

struct VfsRuntime;

// One vise-menu toggle. The binding outlives the callback because the menu
// holds the raw pointer until unregister_item.
struct PresetToggleBinding {
    VfsRuntime* rt = nullptr;
    std::string id;
    std::string label;
    std::string description;
    vise_menu_ext_handle_t handle = 0u;
};

// Dedupes tuning virtual paths and rewrites `<base_dir>/vise-vfs-paths.txt`.
// The mutex guards the set only. File I/O happens after the lock is released.
struct MetaPathTracer {
    static constexpr std::size_t kCap = 16384u;
    static constexpr auto kFlushInterval = std::chrono::seconds(5);

    std::mutex mu{};
    std::unordered_set<std::string> paths{};
    std::uint64_t generation = 0u;
    std::atomic<bool> dirty{false};
    std::filesystem::path output{};
    std::chrono::steady_clock::time_point last_flush{};

    void set_output(std::filesystem::path path) {
        std::lock_guard lock(mu);
        output = std::move(path);
    }

    void observe(const char* filename) {
        if (filename == nullptr || filename[0] == '\0') {
            return;
        }
        std::string key;
        if (!vise_vfs::normalize_vfs_path(filename, key) || !vise_vfs::is_meta_trace_path(key)) {
            return;
        }
        std::lock_guard lock(mu);
        if (paths.size() >= kCap && paths.find(key) == paths.end()) {
            return;
        }
        if (paths.insert(std::move(key)).second) {
            ++generation;
            dirty.store(true, std::memory_order_relaxed);
        }
    }

    void flush_if_due(bool force) {
        if (!dirty.load(std::memory_order_relaxed)) {
            return;
        }
        const auto now = std::chrono::steady_clock::now();
        if (!force && last_flush.time_since_epoch().count() != 0 &&
            (now - last_flush) < kFlushInterval) {
            return;
        }
        if (flush_snapshot()) {
            last_flush = now;
        }
    }

private:
    bool flush_snapshot() {
        std::vector<std::string> lines;
        std::filesystem::path dest;
        std::uint64_t gen = 0u;
        {
            std::lock_guard lock(mu);
            if (!dirty.load(std::memory_order_relaxed) || output.empty()) {
                return false;
            }
            lines.assign(paths.begin(), paths.end());
            dest = output;
            gen = generation;
        }
        std::sort(lines.begin(), lines.end());
        std::filesystem::path tmp = dest;
        tmp += ".tmp";
        {
            std::ofstream out(tmp, std::ios::binary | std::ios::trunc);
            if (!out.is_open()) {
                return false;
            }
            for (const std::string& line : lines) {
                out.write(line.data(), static_cast<std::streamsize>(line.size()));
                out.put('\n');
            }
            out.flush();
            if (!out.good()) {
                return false;
            }
        }
        std::error_code ec;
        std::filesystem::rename(tmp, dest, ec);
        if (ec) {
            std::filesystem::remove(dest, ec);
            ec.clear();
            std::filesystem::rename(tmp, dest, ec);
            if (ec) {
                std::filesystem::remove(tmp, ec);
                return false;
            }
        }
        std::lock_guard lock(mu);
        if (generation == gen) {
            dirty.store(false, std::memory_order_relaxed);
        }
        return true;
    }
};

void on_meta_path(const char* filename, void* user) noexcept;

struct VfsRuntime {
    const vise_host_api_v1* host = nullptr;
    vise_handle_t tick_handle{};
    vise::scarlett::ImageCache image{};
    vise_vfs::AttachRetry device_retry{};
    vise_vfs::AttachRetry stream_retry{};
    vise_vfs::AttachRetry menu_retry{};
    std::filesystem::path plugin_dir;
    std::filesystem::path base_dir;
    std::filesystem::path mods_dir;
    std::filesystem::path stream_dir;
    std::filesystem::path packages_dir;
    std::vector<std::filesystem::path> pkg_stream_roots{};
    std::vector<vise_vfs::xml_presets::PresetRoot> pkg_patch_roots{};
    // PengVIn: Layer 1 override roots registered by sibling native mods via vise:register_vfs.
    std::mutex registered_roots_mutex{};
    std::vector<std::filesystem::path> registered_override_roots{};
    std::mutex rescan_mutex{};
    std::atomic<bool> presets_menu_dirty{false};
    // The game folder, for table merges. Title thread only.
    std::filesystem::path title_root{};
    // Merged shared tables (packages/<id>/tables/), written to mods/.vise_cache/tables/
    // and served as the first package stream root. Title thread only.
    bool tables_served = false;
    // The stock entries the merge read from the game folder, kept across Rescans.
    bool stock_source_logged = false;
    std::map<std::string, std::pair<std::vector<std::uint8_t>, std::string>> stock_entries;
    vise_vfs::VfsConfig config{};
    vise_vfs::VfsIndex index{};
    vise_vfs::XmlPatchStore patch_store{};
    vise_vfs::FiDeviceHook hook{};
    MetaPathTracer meta_tracer{};
    vise_vfs::StreamIndex stream_index{};
    vise_vfs::StreamHook stream_hook{};
    // Title thread only (and shutdown): `.needs` lists of the stream files.
    vise_vfs::NeedsResidency needs{};
    // PengVIn: `.needs` files of the scan before the first tick, for that tick to load. Under rescan_mutex.
    vise_vfs::StreamScanStats early_needs{};
    std::atomic<bool> early_needs_waiting{false};

    std::atomic<bool> verbose_log{false};
    std::atomic<bool> log_first_hits{true};
    std::atomic<bool> rescan_requested{false};
    bool stream_rescan_pending = false;
    std::atomic<bool> status_dump_requested{false};
    std::atomic<bool> stream_sync_needed{false};
    std::atomic<uint64_t> tick_counter{0u};
    const std::chrono::steady_clock::time_point startup = std::chrono::steady_clock::now();
    std::string last_readiness{};
    // Atomic: written by the early-attach watcher thread, read by the tick/menu thread.
    std::atomic<bool> hook_permanently_failed{false};
    std::atomic<bool> stream_hook_permanently_failed{false};
    std::mutex hook_install_mutex{};

    // Early-attach watcher: polls for fiDeviceLocal::sm_Instance and RawStreamer from plugin load
    // instead of waiting for script ticks, which start only after the game has read startup data.
    std::thread attach_watcher{};
    std::atomic<bool> attach_watcher_active{false};
    std::atomic<bool> attach_watcher_stop{false};

    std::mutex hook_log_mutex{};
    bool hook_log_enabled = true;
    std::mutex logged_hits_mutex{};
    std::unordered_set<std::string> logged_first_hits{};
    std::unordered_set<std::string> logged_map_types_hits{};
    // Title thread only. Tracks the last deferred MapTypesStore readiness reason.
    std::string last_map_types_not_ready{};

    // Optional vise-menu extension handles
    const vise_menu_ext_v1* menu_ext = nullptr;
    vise_menu_ext_handle_t submenu_handle = 0u;
    vise_menu_ext_handle_t enable_toggle_handle = 0u;
    vise_menu_ext_handle_t stream_enable_toggle_handle = 0u;
    vise_menu_ext_handle_t rescan_action_handle = 0u;
    vise_menu_ext_handle_t verbose_toggle_handle = 0u;
    vise_menu_ext_handle_t status_action_handle = 0u;
    vise_menu_ext_handle_t l1_stats_handle = 0u;
    vise_menu_ext_handle_t l2_stats_handle = 0u;
    vise_menu_ext_handle_t xml_stats_handle = 0u;
    vise_vfs::xml_presets::PresetRegistry preset_registry{};
    std::vector<std::unique_ptr<PresetToggleBinding>> preset_toggles{};
    std::string last_l1_stats_label{};
    std::string last_l2_stats_label{};
    std::string last_xml_stats_label{};
    std::atomic<bool> menu_stats_dirty{false};
    uint64_t last_anim_catalog_gen = 0u;
    // Title thread only. One headroom line after the stream hook is live.
    bool streaming_pool_headroom_logged = false;

    VfsRuntime() = default;
    VfsRuntime(const VfsRuntime&) = delete;
    VfsRuntime& operator=(const VfsRuntime&) = delete;
};

// The host invokes explicit shutdown. Process exit reclaims an active runtime
// without running a static destructor while its watcher can still use it.
VfsRuntime* g_rt = nullptr;
std::mutex lifecycle_mutex;

void cache_host_image(VfsRuntime& rt) noexcept {
    vise_target_image_info_v1 info{};
    if (vise::Host(rt.host).target_image(&info) == VISE_OK && info.base_address) {
        rt.image.set_host(info.base_address, info.image_size, info.coff_timestamp);
    }
}

uintptr_t title_base(VfsRuntime& rt) noexcept {
    return vise::scarlett::resolve_image(rt.image).base;
}

void log_msg(const vise_host_api_v1* host, vise_log_level_t level, std::string_view msg) noexcept {
    if (host == nullptr) {
        return;
    }
    try {
        vise::Host(host).log(level, msg);
    } catch (...) {
    }
}

void log_hook_event(VfsRuntime& rt, vise_log_level_t level, std::string_view message) {
    std::lock_guard lock(rt.hook_log_mutex);
    if (rt.hook_log_enabled) {
        log_msg(rt.host, level, message);
    }
}

void on_patch_log(void* user, bool warning, const char* line) {
    auto* rt = static_cast<VfsRuntime*>(user);
    if (rt == nullptr || line == nullptr) {
        return;
    }
    log_hook_event(*rt, warning ? VISE_LOG_WARN : VISE_LOG_INFO, line);
}

void on_redirect_hit(const char* vfs_path, const char* local_path, void* user) {
    auto* rt = static_cast<VfsRuntime*>(user);
    if (rt == nullptr || rt->host == nullptr || vfs_path == nullptr || local_path == nullptr) {
        return;
    }
    const bool verbose = rt->verbose_log.load(std::memory_order_relaxed);
    const bool first_only = rt->log_first_hits.load(std::memory_order_relaxed);
    if (!verbose && !first_only) {
        return;
    }

    if (!verbose) {
        std::lock_guard lock(rt->logged_hits_mutex);
        if (rt->logged_first_hits.size() >= 512u ||
            !rt->logged_first_hits.emplace(vfs_path).second) {
            return;
        }
    }

    std::string line = "[vise-vfs] redirect ";
    line.append(vfs_path);
    line.append(" -> ");
    line.append(local_path);
    log_hook_event(*rt, VISE_LOG_INFO, line);
}

bool host_can_emit_event(const vise_host_api_v1* host) noexcept {
    if (host == nullptr || host->abi_major != 1u || host->abi_minor < 3u || host->emit_event == nullptr) {
        return false;
    }
    constexpr uint32_t kEmitEnd = static_cast<uint32_t>(offsetof(vise_host_api_v1, emit_event) +
                                                        sizeof(host->emit_event));
    return host->size >= kEmitEnd;
}

void emit_vfs_event(const vise_host_api_v1* host, const char* name, const std::string& payload) noexcept {
    if (!host_can_emit_event(host) || name == nullptr) {
        return;
    }
    try {
        const vise_str_view_t name_view{name, std::char_traits<char>::length(name)};
        const vise_str_view_t payload_view{payload.data(), payload.size()};
        (void)host->emit_event(host->ctx, name_view, payload_view, VISE_EVENT_EMIT_DEFERRED);
    } catch (...) {
    }
}

std::string_view path_extension(std::string_view path) noexcept {
    const auto slash = path.find_last_of("/\\");
    const std::string_view base = (slash == std::string_view::npos) ? path : path.substr(slash + 1u);
    const auto dot = base.rfind('.');
    if (dot == std::string_view::npos || dot + 1u >= base.size()) {
        return {};
    }
    return base.substr(dot + 1u);
}

bool extension_is_anim(std::string_view ext) noexcept {
    auto lower_eq = [](std::string_view text, std::string_view expect) noexcept {
        if (text.size() != expect.size()) {
            return false;
        }
        for (std::size_t i = 0u; i < text.size(); ++i) {
            char ch = text[i];
            if (ch >= 'A' && ch <= 'Z') {
                ch = static_cast<char>(ch + ('a' - 'A'));
            }
            if (ch != expect[i]) {
                return false;
            }
        }
        return true;
    };
    return lower_eq(ext, "zcd") || lower_eq(ext, "mrf") || lower_eq(ext, "zfd") || lower_eq(ext, "zmmd");
}

void note_anim_registration(VfsRuntime& rt, vise_vfs::StreamEventKind kind, const char* asset_path) {
    if (asset_path == nullptr ||
        (kind != vise_vfs::StreamEventKind::RegisteredAddon &&
         kind != vise_vfs::StreamEventKind::InterceptedAtMount &&
         kind != vise_vfs::StreamEventKind::ReplacedLate)) {
        return;
    }
    if (!extension_is_anim(path_extension(asset_path))) {
        return;
    }
    const auto entries = rt.stream_index.snapshot_entries();
    for (const auto& entry : entries) {
        if (entry.local_utf8_path != asset_path) {
            continue;
        }
        if (!vise_vfs::is_animation_stream_type(entry.file_type_id) &&
            !vise_vfs::is_animation_loose_ext(entry.ext)) {
            return;
        }
        g_anim_catalog.record(entry.file_type_id, entry.ext, entry.stem, entry.hash32, entry.str_index,
                              kind == vise_vfs::StreamEventKind::RegisteredAddon, entry.local_utf8_path);
        const auto stored = g_anim_catalog.entries();
        for (const auto& item : stored) {
            if (item.path == entry.local_utf8_path) {
                const std::string payload = g_anim_catalog.entry_json(item);
                emit_vfs_event(rt.host, "vise.vfs.anim_registered", payload);
                if (vise_vfs::should_emit_animgraph_registered(kind, item.file_type_id, entry.ext)) {
                    emit_vfs_event(rt.host, vise_vfs::kAnimGraphRegisteredEvent, payload);
                }
                break;
            }
        }
        rt.menu_stats_dirty.store(true, std::memory_order_release);
        return;
    }
}

void publish_anim_catalog(VfsRuntime& rt) {
    const uint64_t gen = g_anim_catalog.generation();
    if (gen == rt.last_anim_catalog_gen) {
        return;
    }
    const auto counts = g_anim_catalog.counts();
    std::string payload = "{\"generation\":";
    payload += std::to_string(gen);
    payload += ",\"clip_dicts\":";
    payload += std::to_string(counts.clip_dicts);
    payload += ",\"network_defs\":";
    payload += std::to_string(counts.network_defs);
    payload += ",\"frame_filters\":";
    payload += std::to_string(counts.frame_filters);
    payload += "}";
    emit_vfs_event(rt.host, "vise.vfs.anim_catalog_updated", payload);
    rt.last_anim_catalog_gen = gen;
    rt.menu_stats_dirty.store(true, std::memory_order_release);
}

void on_stream_event(vise_vfs::StreamEventKind kind,
                     const char* asset_path,
                     const char* detail,
                     void* user) {
    auto* rt = static_cast<VfsRuntime*>(user);
    if (rt == nullptr || rt->host == nullptr) {
        return;
    }
    note_anim_registration(*rt, kind, asset_path);
    if (kind == vise_vfs::StreamEventKind::RegisteredAddon) {
        // Ensure the next title tick runs MapTypesStore permanent requests promptly
        // even if the add-on registered after tick 1's initial sync pass.
        rt->stream_sync_needed.store(true, std::memory_order_release);
    }

    const bool verbose = rt->verbose_log.load(std::memory_order_relaxed);
    const bool first_only = rt->log_first_hits.load(std::memory_order_relaxed);
    const bool is_warn = (kind == vise_vfs::StreamEventKind::BindFailed ||
                          kind == vise_vfs::StreamEventKind::SyncError ||
                          kind == vise_vfs::StreamEventKind::SkippedLoaded);
    const bool is_map_types = (kind == vise_vfs::StreamEventKind::RequestedMapTypes);

    if (kind == vise_vfs::StreamEventKind::Bound && !verbose) {
        return;
    }
    if (!is_warn && !is_map_types && !verbose && !first_only) {
        return;
    }
    if (!is_warn && !verbose && asset_path != nullptr) {
        std::lock_guard lock(rt->logged_hits_mutex);
        if (is_map_types) {
            if (rt->logged_map_types_hits.size() >= 2048u ||
                !rt->logged_map_types_hits.emplace(asset_path).second) {
                return;
            }
        } else {
            std::string key = "stream:";
            key.append(vise_vfs::stream_event_kind_name(kind));
            key.push_back(':');
            key.append(asset_path);
            if (rt->logged_first_hits.size() >= 1024u ||
                !rt->logged_first_hits.emplace(std::move(key)).second) {
                return;
            }
        }
    }

    std::string line = "[vise-vfs] [stream:";
    line.append(vise_vfs::stream_event_kind_name(kind));
    line.append("] ");
    if (asset_path != nullptr) {
        line.append(asset_path);
    }
    if (detail != nullptr && detail[0] != '\0') {
        line.append(" (");
        line.append(detail);
        line.append(")");
    }
    const auto level = kind == vise_vfs::StreamEventKind::BindFailed ? VISE_LOG_ERROR
                     : is_warn ? VISE_LOG_WARN : VISE_LOG_INFO;
    log_hook_event(*rt, level, line);
}

// Reads the `.needs` sidecars of a stream scan. Sets held for a list the scan changed
// or dropped are let go; an unchanged list keeps its own.
void load_stream_needs(VfsRuntime& rt, const vise_vfs::StreamScanStats& st) {
    std::vector<std::string> messages;
    auto lists = vise_vfs::load_needs(st.needs_sidecars, rt.stream_index.snapshot_entries(), messages);
    for (std::size_t i = 0u; i < messages.size() && i < 64u; ++i) {
        log_msg(rt.host, VISE_LOG_WARN, "[vise-vfs] [needs] " + messages[i]);
    }
    if (!st.needs_sidecars.empty()) {
        std::size_t keys = 0u;
        for (const auto& list : lists) {
            keys += list.keys.size();
        }
        log_msg(rt.host, VISE_LOG_INFO,
                "[vise-vfs] [needs] " + std::to_string(lists.size()) + " of " +
                    std::to_string(st.needs_sidecars.size()) + " .needs list(s) used, " +
                    std::to_string(keys) + " texture key(s)");
    }
    std::vector<std::string> lines;
    rt.stream_hook.replace_needed_textures(rt.needs, std::move(lists), lines);
    for (const auto& line : lines) {
        log_msg(rt.host, VISE_LOG_WARN, "[vise-vfs] [needs] " + line);
    }
}

void format_stream_scan_summary(VfsRuntime& rt, const vise_vfs::StreamScanStats& st, const char* reason) {
    const auto u8_root = rt.stream_dir.u8string();
    const std::string root_str(reinterpret_cast<const char*>(u8_root.data()), u8_root.size());

    if (!st.root_exists) {
        log_msg(rt.host, VISE_LOG_INFO,
                "[vise-vfs] " + std::string(reason) + ": stream folder not present at '" +
                root_str + "' (drop single streaming assets into mods/stream/)");
        return;
    }

    char buf[512];
    std::snprintf(buf, sizeof(buf),
                  "[vise-vfs] %s: %zu stream asset(s) (%llu KB, ignored=%zu)",
                  reason,
                  st.file_count,
                  static_cast<unsigned long long>(st.total_bytes / 1024u),
                  st.skipped_ignored);
    log_msg(rt.host, VISE_LOG_INFO, buf);

    if (st.skipped_long_paths > 0u) {
        char warn[256];
        std::snprintf(warn, sizeof(warn),
                      "[vise-vfs] skipped %zu stream file(s) exceeding RAGE local path limit (%zu bytes)",
                      st.skipped_long_paths, vise_vfs::kStreamMaxPathBytes);
        log_msg(rt.host, VISE_LOG_WARN, warn);
    }
    if (st.skipped_symlinks > 0u) {
        char warn[192];
        std::snprintf(warn, sizeof(warn),
                      "[vise-vfs] skipped %zu symlink(s) in mods/stream/ for safety",
                      st.skipped_symlinks);
        log_msg(rt.host, VISE_LOG_WARN, warn);
    }
    if (st.skipped_stem_collisions > 0u) {
        char warn[192];
        std::snprintf(warn, sizeof(warn),
                      "[vise-vfs] skipped %zu duplicate stream stem(s); first sorted path wins",
                      st.skipped_stem_collisions);
        log_msg(rt.host, VISE_LOG_WARN, warn);
        for (const auto& note : st.stem_collisions) {
            log_msg(rt.host, VISE_LOG_WARN, "[vise-vfs] stem collision: " + note);
        }
    }
}

void log_streaming_pool_headroom_once(VfsRuntime& rt) noexcept {
    if (rt.streaming_pool_headroom_logged || !rt.stream_hook.installed()) {
        return;
    }
    rt.streaming_pool_headroom_logged = true;
    try {
        const auto pools = vise_vfs::snapshot_streaming_pools_1021(title_base(rt));
        const std::string summary = vise_vfs::format_addon_pool_headroom_summary(pools);
        if (summary.empty()) {
            return;
        }
        const bool low = summary.find("[LOW]") != std::string::npos;
        log_msg(rt.host, low ? VISE_LOG_WARN : VISE_LOG_INFO,
                std::string("[vise-vfs] streaming pool headroom: ") + summary);
    } catch (...) {
    }
}

void log_stream_sync_summary(VfsRuntime& rt, const vise_vfs::StreamSyncSummary& s) {
    if (s.bound_now == 0u && s.addons_registered == 0u && s.map_types_requested == 0u &&
        s.late_replacements == 0u && s.skipped_loaded == 0u && s.failures == 0u) {
        return;
    }
    char buf[448];
    if (s.not_ready > 0u) {
        std::snprintf(buf, sizeof(buf),
                      "[vise-vfs] stream sync: bound=%zu addons=%zu map_types=%zu late_replacements=%zu skipped_loaded=%zu failures=%zu not_ready=%zu",
                      s.bound_now,
                      s.addons_registered,
                      s.map_types_requested,
                      s.late_replacements,
                      s.skipped_loaded,
                      s.failures,
                      s.not_ready);
    } else {
        std::snprintf(buf, sizeof(buf),
                      "[vise-vfs] stream sync: bound=%zu addons=%zu map_types=%zu late_replacements=%zu skipped_loaded=%zu failures=%zu",
                      s.bound_now,
                      s.addons_registered,
                      s.map_types_requested,
                      s.late_replacements,
                      s.skipped_loaded,
                      s.failures);
    }
    log_msg(rt.host, (s.failures > 0u || s.skipped_loaded > 0u) ? VISE_LOG_WARN : VISE_LOG_INFO, buf);
}

void format_scan_summary(VfsRuntime& rt, const vise_vfs::ScanStats& st, const char* reason) {
    const auto u8_root = rt.mods_dir.u8string();
    const std::string root_str(reinterpret_cast<const char*>(u8_root.data()), u8_root.size());

    if (!st.root_exists) {
        log_msg(rt.host, VISE_LOG_INFO,
                "[vise-vfs] " + std::string(reason) + ": mods folder not present at '" +
                root_str + "' (create mods/<mount>/<path>, e.g. mods/common/data/...)");
        return;
    }

    std::string mounts_str;
    for (std::size_t i = 0u; i < st.mounts.size(); ++i) {
        if (i > 0u) {
            mounts_str.append(", ");
        }
        mounts_str.append(st.mounts[i]);
        mounts_str.append(":/");
    }
    if (mounts_str.empty()) {
        mounts_str = "none";
    }

    char buf[512];
    std::snprintf(buf, sizeof(buf),
                  "[vise-vfs] %s: %zu loose override(s) across %zu mount(s) [%s] (%llu KB)",
                  reason,
                  st.file_count,
                  st.mount_count,
                  mounts_str.c_str(),
                  static_cast<unsigned long long>(st.total_bytes / 1024u));
    log_msg(rt.host, VISE_LOG_INFO, buf);

    if (st.skipped_long_paths > 0u) {
        char warn[256];
        std::snprintf(warn, sizeof(warn),
                      "[vise-vfs] skipped %zu file(s) exceeding RAGE local path limit (%zu bytes)",
                      st.skipped_long_paths, vise_vfs::kRageLocalMaxPathBytes);
        log_msg(rt.host, VISE_LOG_WARN, warn);
    }
    if (st.skipped_symlinks > 0u) {
        char warn[192];
        std::snprintf(warn, sizeof(warn),
                      "[vise-vfs] skipped %zu symlink(s) in mods/ for safety",
                      st.skipped_symlinks);
        log_msg(rt.host, VISE_LOG_WARN, warn);
    }
    if (st.skipped_case_collisions > 0u) {
        char warn[192];
        std::snprintf(warn, sizeof(warn),
                      "[vise-vfs] skipped %zu case-folded mount collision(s); first sorted path wins",
                      st.skipped_case_collisions);
        log_msg(rt.host, VISE_LOG_WARN, warn);
        for (const auto& note : st.case_collisions) {
            log_msg(rt.host, VISE_LOG_WARN, "[vise-vfs] mount collision: " + note);
        }
    }
}

void log_status_snapshot(VfsRuntime& rt) {
    const auto st = rt.index.stats();
    const auto cnt = rt.index.counters();
    const auto stream_st = rt.stream_index.stats();
    const auto stream_sc = rt.stream_index.state_counts();
    const auto stream_cnt = rt.stream_index.counters();
    char buf[768];
    std::snprintf(buf, sizeof(buf),
                  "[vise-vfs] status: hook=%s enabled=%s files=%zu mounts=%zu lookups=%llu hits=%llu rewrites=%llu | "
                  "stream_hook=%s stream_enabled=%s stream_files=%zu stream_bound=%zu stream_failed=%zu "
                  "mount_intercepts=%llu addons=%llu late_replacements=%llu skipped_loaded=%llu",
                  rt.hook.installed() ? "active" : (rt.hook_permanently_failed ? "failed" : "deferred"),
                  rt.index.enabled() ? "on" : "off",
                  st.file_count,
                  st.mount_count,
                  static_cast<unsigned long long>(cnt.lookups_total),
                  static_cast<unsigned long long>(cnt.redirect_hits),
                  static_cast<unsigned long long>(cnt.device_calls_rewritten),
                  rt.stream_hook.installed() ? "active" : (rt.stream_hook_permanently_failed.load(std::memory_order_acquire) ? "failed" : "deferred"),
                  rt.stream_index.enabled() ? "on" : "off",
                  stream_st.file_count,
                  stream_sc.active_bound(),
                  stream_sc.failed,
                  static_cast<unsigned long long>(stream_cnt.mount_intercepts),
                  static_cast<unsigned long long>(stream_cnt.addons_registered),
                  static_cast<unsigned long long>(stream_cnt.late_replacements),
                  static_cast<unsigned long long>(stream_cnt.skipped_loaded));
    log_msg(rt.host, VISE_LOG_INFO, buf);
}

void log_patch_scan(VfsRuntime& rt, const vise_vfs::PatchScanStats& st) {
    char buf[256];
    std::snprintf(buf, sizeof(buf),
                  "[vise-vfs] patch scan: %zu file(s), %zu target(s), 0 conflict(s), 0 binary-skip(s)",
                  st.files_ok, st.targets);
    log_msg(rt.host, st.errors > 0u || st.warnings > 0u ? VISE_LOG_WARN : VISE_LOG_INFO, buf);
    if (st.warnings > 0u || st.errors > 0u) {
        char extra[160];
        std::snprintf(extra, sizeof(extra),
                      "[vise-vfs] patch scan warnings=%zu errors=%zu skipped=%zu",
                      st.warnings, st.errors, st.skipped);
        log_msg(rt.host, VISE_LOG_WARN, extra);
    }
    for (const std::string& message : st.messages) {
        log_msg(rt.host, VISE_LOG_WARN, std::string("[vise-vfs] patch warning: ") + message);
    }
}

struct PackageVfsRoots {
    std::vector<std::filesystem::path> overrides;
    std::vector<std::filesystem::path> stream;
    std::vector<vise_vfs::xml_presets::PresetRoot> patches;
    std::vector<vise_vfs::table_merge::PackageTables> tables;
};

PackageVfsRoots collect_package_vfs_roots(VfsRuntime& rt) {
    PackageVfsRoots roots{};
    if (!rt.config.enable_package_assets || rt.packages_dir.empty()) {
        return roots;
    }
    const auto scan = vise::mod_package::scan_packages(rt.packages_dir);
    if (!scan.root_error.empty()) {
        log_msg(rt.host, VISE_LOG_WARN, "[vise-vfs] " + scan.root_error);
        return roots;
    }
    for (const auto& entry : scan.active) {
        if (!entry.valid || entry.disabled) {
            continue;
        }
        if (auto dir = vise::mod_package::package_subdir_if_valid(entry, "overrides"); !dir.empty()) {
            roots.overrides.push_back(std::move(dir));
        }
        if (auto dir = vise::mod_package::package_subdir_if_valid(entry, "stream"); !dir.empty()) {
            roots.stream.push_back(std::move(dir));
        }
        if (auto dir = vise::mod_package::package_subdir_if_valid(entry, "patches"); !dir.empty()) {
            roots.patches.push_back(vise_vfs::xml_presets::PresetRoot{
                "@pkg/" + entry.id + "/patches", std::move(dir)});
        }
        if (auto dir = vise::mod_package::package_subdir_if_valid(entry, "tables"); !dir.empty()) {
            roots.tables.push_back(vise_vfs::table_merge::PackageTables{entry.id, std::move(dir)});
        }
    }
    return roots;
}

std::vector<std::filesystem::path> combine_override_roots(
    VfsRuntime& rt,
    const std::vector<std::filesystem::path>& pkg_overrides) {
    std::vector<std::filesystem::path> out = pkg_overrides;
    std::lock_guard lock(rt.registered_roots_mutex);
    out.insert(out.end(), rt.registered_override_roots.begin(), rt.registered_override_roots.end());
    return out;
}

// The folder the title's files are in. Empty when not found.
std::filesystem::path find_title_root(std::string& tried) {
    std::filesystem::path root = vise_vfs::platform::title_dir(); // PengVIn: the host knows it
    std::error_code ec;
    if (root.is_absolute() && std::filesystem::is_directory(root / "data" / "ttdb", ec)) {
        return root;
    }
    tried = root.empty() ? std::string(" nothing (the host gave no folder)")
                         : " " + vise_vfs::table_merge::detail::path_utf8(root);
    return {};
}

void collect_registered_patch_roots(const std::filesystem::path& root,
                                    std::size_t reg_index,
                                    std::vector<vise_vfs::xml_presets::PresetRoot>& out) {
    const std::string base_prefix = "@reg/" + std::to_string(reg_index);
    std::error_code ec;
    const auto top_patches = root / "patches";
    if (!std::filesystem::is_symlink(top_patches, ec) && !ec &&
        std::filesystem::is_directory(top_patches, ec) && !ec) {
        out.push_back(vise_vfs::xml_presets::PresetRoot{base_prefix + "/patches", top_patches});
    }
    ec.clear();
    std::filesystem::directory_iterator top(
        root, std::filesystem::directory_options::skip_permission_denied, ec);
    const std::filesystem::directory_iterator end{};
    for (; !ec && top != end; top.increment(ec)) {
        const auto& entry = *top;
        std::error_code entry_ec;
        if (entry.is_symlink(entry_ec) || entry_ec || !entry.is_directory(entry_ec) || entry_ec) {
            continue;
        }
        const auto u8_name = entry.path().filename().u8string();
        const std::string lower = vise_vfs::detail::to_lower_ascii(
            std::string_view(reinterpret_cast<const char*>(u8_name.data()), u8_name.size()));
        if (lower.empty() || lower.front() == '.' || lower == "patches" || lower == "stream" ||
            lower == "textures" || vise_vfs::vfs_detail::has_control_chars(lower)) {
            continue;
        }
        const auto sub_patches = entry.path() / "patches";
        entry_ec.clear();
        if (!std::filesystem::is_symlink(sub_patches, entry_ec) && !entry_ec &&
            std::filesystem::is_directory(sub_patches, entry_ec) && !entry_ec) {
            out.push_back(vise_vfs::xml_presets::PresetRoot{
                base_prefix + "/" + lower + "/patches", sub_patches});
        }
    }
}

std::vector<vise_vfs::xml_presets::PresetRoot> combine_patch_roots(
    VfsRuntime& rt,
    const std::vector<vise_vfs::xml_presets::PresetRoot>& pkg_patches) {
    std::vector<vise_vfs::xml_presets::PresetRoot> out = pkg_patches;
    std::vector<std::filesystem::path> roots;
    {
        std::lock_guard lock(rt.registered_roots_mutex);
        roots = rt.registered_override_roots;
    }
    for (std::size_t i = 0u; i < roots.size(); ++i) {
        collect_registered_patch_roots(roots[i], i + 1u, out);
    }
    return out;
}

bool has_title_exe(const std::filesystem::path& dir) {
    std::error_code ec;
    return dir.is_absolute() && std::filesystem::is_regular_file(dir / vise_vfs::rpf9::Title::kExeName, ec);
}

// Merges the packages' shared-table contributions into copies of the stock entries,
// read from the title's own archives, and writes them to mods/.vise_cache/tables/.
// Returns the package stream roots with that folder first when it serves anything, so
// a merged table wins over a package's whole copy and loses to a loose mods/stream/ file.
std::vector<std::filesystem::path> merge_tables(VfsRuntime& rt, const PackageVfsRoots& roots, const char* label) {
    namespace tmg = vise_vfs::table_merge;
    std::vector<std::filesystem::path> stream = roots.stream;
    const std::filesystem::path out_dir = rt.mods_dir / ".vise_cache" / "tables";
    std::vector<tmg::BuiltEntry> built;
    tmg::LoadReport report;
    if (rt.config.enable_table_merge && !roots.tables.empty()) {
        if (rt.title_root.empty()) {
            std::string tried;
            rt.title_root = find_title_root(tried);
            if (rt.title_root.empty()) {
                log_msg(rt.host, VISE_LOG_WARN,
                        "[vise-vfs] table merge: game folder not found; tried:" + tried);
            }
        }
        if (!rt.title_root.empty() && !rt.stock_source_logged) {
            rt.stock_source_logged = true;
            if (has_title_exe(rt.title_root)) {
                log_msg(rt.host, VISE_LOG_INFO,
                        "[vise-vfs] table merge: stock entries from " + tmg::detail::path_utf8(rt.title_root));
            } else {
                log_msg(rt.host, VISE_LOG_WARN, "[vise-vfs] table merge: no game_scarlett_master.exe in " +
                                                    tmg::detail::path_utf8(rt.title_root));
            }
        }
        // The title's archives are opened only for entries not read before.
        std::unique_ptr<vise_vfs::rpf9::Title> title;
        const tmg::StockReader stock = [&rt, &title](const tmg::StockRef& ref, tmg::Bytes& loose, std::string& ext,
                                                     std::string& why) {
            const std::string key = ref.describe() + "/0x" + tmg::detail::hex64(ref.entry);
            if (const auto it = rt.stock_entries.find(key); it != rt.stock_entries.end()) {
                loose = it->second.first;
                ext = it->second.second;
                return true;
            }
            if (!has_title_exe(rt.title_root)) {
                why = "game folder not found";
                return false;
            }
            if (!title) {
                title = std::make_unique<vise_vfs::rpf9::Title>(rt.title_root);
            }
            if (!tmg::title_reader(*title, tmg::kMaxFileBytes)(ref, loose, ext, why)) {
                return false;
            }
            rt.stock_entries.emplace(key, std::make_pair(loose, ext));
            return true;
        };
        try {
            built = tmg::load(roots.tables, stock, report);
        } catch (const std::exception& ex) {
            log_msg(rt.host, VISE_LOG_WARN, std::string("[vise-vfs] table merge (") + label + "): failed (" +
                                                ex.what() + "); no merged tables served");
            built.clear();
        }
    }
    std::string error;
    bool published = false;
    try {
        published = tmg::publish(out_dir, built, error);
    } catch (const std::exception& ex) {
        error = ex.what();
    }
    if (!published) {
        log_msg(rt.host, VISE_LOG_WARN, std::string("[vise-vfs] table merge (") + label +
                                            "): cannot write mods/.vise_cache/tables (" + error +
                                            "); no merged tables served");
        built.clear();
    }
    const bool had = rt.tables_served;
    rt.tables_served = !built.empty();
    if (report.manifests > 0u || had) {
        const bool problems = report.skipped > 0u || report.bad_manifests > 0u;
        log_msg(rt.host, problems ? VISE_LOG_WARN : VISE_LOG_INFO, tmg::format_summary(report, label));
        for (const std::string& line : report.built) {
            log_msg(rt.host, VISE_LOG_INFO, "[vise-vfs] table merge: " + line);
        }
        for (const std::string& message : report.messages) {
            log_msg(rt.host, VISE_LOG_WARN, "[vise-vfs] table merge: " + message);
        }
        if (report.dropped_messages > 0u) {
            log_msg(rt.host, VISE_LOG_WARN,
                    "[vise-vfs] table merge: " + std::to_string(report.dropped_messages) + " more line(s) not shown");
        }
    }
    if (rt.tables_served) {
        stream.insert(stream.begin(), out_dir);
    }
    return stream;
}

void scan_xml_patches(VfsRuntime& rt,
                      const std::vector<vise_vfs::xml_presets::PresetRoot>& extra_roots) {
    rt.patch_store.set_log(&on_patch_log, &rt);
    rt.patch_store.set_log_conflicts(rt.config.log_patch_conflicts);
    if (!rt.config.enable_xml_patches) {
        rt.patch_store.clear();
        rt.hook.set_patch_store(nullptr);
        log_msg(rt.host, VISE_LOG_INFO, "[vise-vfs] xml patches disabled");
        return;
    }
    const auto st = rt.patch_store.scan(rt.mods_dir, extra_roots);
    rt.hook.set_patch_store(&rt.patch_store);
    log_patch_scan(rt, st);
}

#if defined(_WIN32) && !defined(PENGVIN_NATIVE)
std::filesystem::path current_module_dir() {
    HMODULE mod = nullptr;
    if (!GetModuleHandleExW(
            GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
            reinterpret_cast<LPCWSTR>(&current_module_dir),
            &mod) || mod == nullptr) {
        return std::filesystem::current_path();
    }
    wchar_t path_buf[MAX_PATH * 4u]{};
    const DWORD len = GetModuleFileNameW(mod, path_buf, static_cast<DWORD>(std::size(path_buf)));
    if (len == 0u || len >= std::size(path_buf)) {
        return std::filesystem::current_path();
    }
    return std::filesystem::path(path_buf).parent_path();
}
#else
std::filesystem::path current_module_dir() {
    // PengVIn: built into libvise, so <VISE mod folder>/plugins plays the plugin folder.
    return vise_vfs::platform::plugin_dir();
}
#endif

std::filesystem::path utf8_to_path(std::string_view utf8) {
    return std::filesystem::path(
        std::u8string_view(reinterpret_cast<const char8_t*>(utf8.data()), utf8.size()));
}

std::filesystem::path resolve_base_dir(const std::filesystem::path& plugin_dir) {
    const auto u8_leaf = plugin_dir.filename().u8string();
    const std::string_view leaf(
        reinterpret_cast<const char*>(u8_leaf.data()), u8_leaf.size());
    const std::string lower = vise_vfs::detail::to_lower_ascii(leaf);
    if (lower == "plugins" && plugin_dir.has_parent_path()) {
        return plugin_dir.parent_path();
    }
    return plugin_dir;
}

void VISE_CALL menu_on_toggle_enabled(void* user, int32_t enabled) {
    auto* rt = static_cast<VfsRuntime*>(user);
    if (rt == nullptr) {
        return;
    }
    const bool on = (enabled != 0);
    rt->index.set_enabled(on);
    rt->menu_stats_dirty.store(true, std::memory_order_release);
    log_msg(rt->host, VISE_LOG_INFO,
            std::string("[vise-vfs] loose-file redirection ") + (on ? "ENABLED" : "DISABLED"));
}

void VISE_CALL menu_on_toggle_stream_enabled(void* user, int32_t enabled) {
    auto* rt = static_cast<VfsRuntime*>(user);
    if (rt == nullptr) {
        return;
    }
    const bool on = (enabled != 0);
    rt->stream_index.set_enabled(on);
    if (on) {
        rt->stream_sync_needed.store(true, std::memory_order_release);
    }
    rt->menu_stats_dirty.store(true, std::memory_order_release);
    log_msg(rt->host, VISE_LOG_INFO,
            std::string("[vise-vfs] stream overrides (mods/stream/) ") + (on ? "ENABLED" : "DISABLED"));
}

void VISE_CALL menu_on_rescan(void* user) {
    auto* rt = static_cast<VfsRuntime*>(user);
    if (rt != nullptr) {
        rt->rescan_requested.store(true, std::memory_order_release);
    }
}

void VISE_CALL menu_on_toggle_verbose(void* user, int32_t enabled) {
    auto* rt = static_cast<VfsRuntime*>(user);
    if (rt == nullptr) {
        return;
    }
    const bool on = (enabled != 0);
    rt->verbose_log.store(on, std::memory_order_release);
    log_msg(rt->host, VISE_LOG_INFO,
            std::string("[vise-vfs] verbose redirect logging ") + (on ? "ON" : "OFF"));
}

void VISE_CALL menu_on_dump_status(void* user) {
    auto* rt = static_cast<VfsRuntime*>(user);
    if (rt != nullptr) {
        rt->status_dump_requested.store(true, std::memory_order_release);
    }
}

void clear_preset_menu_toggles(VfsRuntime& rt) noexcept {
    if (rt.menu_ext != nullptr) {
        for (const auto& slot : rt.preset_toggles) {
            if (slot && slot->handle != 0u && rt.menu_ext->unregister_item != nullptr) {
                try {
                    (void)rt.menu_ext->unregister_item(slot->handle);
                } catch (...) {
                }
            }
        }
    }
    rt.preset_toggles.clear();
}

void VISE_CALL menu_on_toggle_preset(void* user, int32_t enabled) {
    auto* slot = static_cast<PresetToggleBinding*>(user);
    if (slot == nullptr || slot->rt == nullptr) {
        return;
    }
    VfsRuntime* rt = slot->rt;
    const bool on = enabled != 0;
    if (!rt->preset_registry.toggle_preset(slot->id, on)) {
        log_msg(rt->host, VISE_LOG_WARN,
                std::string("[vise-vfs] preset toggle failed: ") + rt->preset_registry.last_error());
        return;
    }
    if (!rt->preset_registry.save_state(rt->mods_dir)) {
        log_msg(rt->host, VISE_LOG_WARN, "[vise-vfs] failed to write mods/.vise_presets.json");
        return;
    }
    if (rt->menu_ext != nullptr && rt->menu_ext->set_toggle_state != nullptr) {
        for (const auto& other : rt->preset_toggles) {
            if (!other || other.get() == slot || other->handle == 0u) {
                continue;
            }
            bool other_on = false;
            for (const auto& preset : rt->preset_registry.presets()) {
                if (preset.id == other->id) {
                    other_on = preset.enabled;
                    break;
                }
            }
            (void)rt->menu_ext->set_toggle_state(other->handle, other_on ? 1 : 0);
        }
    }
    rt->rescan_requested.store(true, std::memory_order_release);
    log_msg(rt->host, VISE_LOG_INFO,
            std::string("[vise-vfs] preset ") + slot->id + (on ? " ENABLED" : "DISABLED"));
}

void register_preset_menu_toggles(VfsRuntime& rt) {
    if (rt.menu_ext == nullptr || rt.menu_ext->register_toggle == nullptr) {
        return;
    }
    clear_preset_menu_toggles(rt);
    if (!rt.preset_registry.scan(rt.mods_dir, rt.pkg_patch_roots)) {
        const std::string& error = rt.preset_registry.last_error();
        log_msg(rt.host, VISE_LOG_WARN,
                std::string("[vise-vfs] preset discovery skipped") +
                    (error.empty() ? std::string() : (": " + error)));
        return;
    }
    if (!rt.preset_registry.last_error().empty()) {
        log_msg(rt.host, VISE_LOG_WARN,
                std::string("[vise-vfs] preset discovery: ") + rt.preset_registry.last_error());
    }
    for (const auto& preset : rt.preset_registry.presets()) {
        auto slot = std::make_unique<PresetToggleBinding>();
        slot->rt = &rt;
        slot->id = preset.id;
        slot->label = preset.title;
        slot->description = preset.description.empty() ? std::string("XML tuning preset.") : preset.description;
        PresetToggleBinding* raw = slot.get();
        const vise_status_t status = rt.menu_ext->register_toggle(
            kMenuPageId,
            raw->label.c_str(),
            raw->description.c_str(),
            preset.enabled ? 1 : 0,
            &menu_on_toggle_preset,
            raw,
            &raw->handle);
        if (status != VISE_OK || raw->handle == 0u) {
            continue;
        }
        rt.preset_toggles.push_back(std::move(slot));
    }
}

void refresh_vise_menu_stats(VfsRuntime& rt, bool force = false) {
    if (rt.menu_ext == nullptr) {
        return;
    }
    const auto st = rt.index.stats();
    const auto cnt = rt.index.counters();
    const auto stream_st = rt.stream_index.stats();
    const auto stream_sc = rt.stream_index.state_counts();
    const auto stream_cnt = rt.stream_index.counters();

    const std::string l1_label = vise_vfs::format_layer1_menu_status(
        st, cnt, rt.hook.installed(), rt.hook_permanently_failed, rt.index.enabled());
    const auto anim_counts = g_anim_catalog.counts();
    const std::string l2_label = vise_vfs::format_layer2_menu_status(
        stream_st, stream_sc, rt.stream_hook.installed(),
        rt.stream_hook_permanently_failed.load(std::memory_order_acquire),
        rt.stream_index.enabled(),
        anim_counts.clip_dicts,
        anim_counts.network_defs);

    const auto patch_stats = rt.patch_store.stats();
    const std::string xml_label = vise_vfs::format_xml_patch_menu_status(
        rt.config.enable_xml_patches, patch_stats.files_ok, patch_stats.targets, patch_stats.warnings);

    if (!force &&
        l1_label == rt.last_l1_stats_label &&
        l2_label == rt.last_l2_stats_label &&
        xml_label == rt.last_xml_stats_label) {
        return;
    }

    if (rt.l1_stats_handle != 0u) {
        (void)rt.menu_ext->unregister_item(rt.l1_stats_handle);
        rt.l1_stats_handle = 0u;
    }
    if (rt.l2_stats_handle != 0u) {
        (void)rt.menu_ext->unregister_item(rt.l2_stats_handle);
        rt.l2_stats_handle = 0u;
    }
    if (rt.xml_stats_handle != 0u) {
        (void)rt.menu_ext->unregister_item(rt.xml_stats_handle);
        rt.xml_stats_handle = 0u;
    }

    char l1_desc[240]{};
    std::snprintf(l1_desc, sizeof(l1_desc),
                  "Layer 1 fiDevice VFS (mods/): %zu loose mount(s), %zu override file(s), "
                  "%llu lookup(s), %llu hit(s). Press Enter to log full stats.",
                  st.mount_count,
                  st.file_count,
                  static_cast<unsigned long long>(cnt.lookups_total),
                  static_cast<unsigned long long>(cnt.redirect_hits));

    char l2_desc[240]{};
    std::snprintf(l2_desc, sizeof(l2_desc),
                  "Layer 2 RawStreamer (mods/stream/): %zu bound, %zu failed, %llu mount intercept(s), "
                  "%llu add-on(s), %llu late replace(s). Press Enter to log full stats.",
                  stream_sc.active_bound(),
                  stream_sc.failed,
                  static_cast<unsigned long long>(stream_cnt.mount_intercepts),
                  static_cast<unsigned long long>(stream_cnt.addons_registered),
                  static_cast<unsigned long long>(stream_cnt.late_replacements));

    (void)rt.menu_ext->register_action(
        kMenuPageId,
        l1_label.c_str(),
        l1_desc,
        &menu_on_dump_status,
        &rt,
        &rt.l1_stats_handle);

    (void)rt.menu_ext->register_action(
        kMenuPageId,
        l2_label.c_str(),
        l2_desc,
        &menu_on_dump_status,
        &rt,
        &rt.l2_stats_handle);

    char xml_desc[240]{};
    std::snprintf(xml_desc, sizeof(xml_desc),
                  "Declarative XML patches (.vpatch.json). %zu loaded, %zu target(s), %zu warning(s), %zu error(s). "
                  "Merged files land in mods/.vise_cache/.",
                  patch_stats.files_ok, patch_stats.targets, patch_stats.warnings, patch_stats.errors);
    (void)rt.menu_ext->register_action(
        kMenuPageId,
        xml_label.c_str(),
        xml_desc,
        &menu_on_dump_status,
        &rt,
        &rt.xml_stats_handle);

    rt.last_l1_stats_label = l1_label;
    rt.last_l2_stats_label = l2_label;
    rt.last_xml_stats_label = xml_label;
}

void try_attach_vise_menu(VfsRuntime& rt) {
    if (rt.menu_ext != nullptr) {
        return;
    }
#if defined(_WIN32) && !defined(PENGVIN_NATIVE)
    HMODULE menu_mod = GetModuleHandleW(L"vise-menu.asi");
    if (menu_mod == nullptr) {
        return;
    }
    auto getter = reinterpret_cast<vise_menu_get_ext_v1_fn>(
        GetProcAddress(menu_mod, "vise_menu_get_ext_v1"));
    if (getter == nullptr) {
        return;
    }
    const vise_menu_ext_v1* ext = getter();
#else
    // PengVIn: VISE Menu is built into libvise, this library.
    const auto* ext = static_cast<const vise_menu_ext_v1*>(vise_vfs::platform::menu_extension());
#endif
    if (!menu_ext_compatible(ext)) {
        return;
    }

    if (ext->register_submenu(
            kMenuPageId,
            "VISE VFS (mods/ & stream/)",
            "Layer 1 loose mount overrides (mods/) and Layer 2 single streaming assets (mods/stream/) with zero RPF edits.",
            &rt.submenu_handle) != VISE_OK) {
        return;
    }

    (void)ext->register_toggle(
        kMenuPageId,
        "Enable Loose-File Redirection",
        "Toggle live mods/ loose-file overrides on or off without restarting.",
        rt.index.enabled() ? 1 : 0,
        &menu_on_toggle_enabled,
        &rt,
        &rt.enable_toggle_handle);

    (void)ext->register_toggle(
        kMenuPageId,
        "Enable Stream Overrides (mods/stream/)",
        "Toggle Layer 2 mods/stream/ single-file streaming overrides and add-on assets.",
        rt.stream_index.enabled() ? 1 : 0,
        &menu_on_toggle_stream_enabled,
        &rt,
        &rt.stream_enable_toggle_handle);

    (void)ext->register_action(
        kMenuPageId,
        "Rescan mods/ & mods/stream/",
        "Hot-reload both mods/ loose overrides and mods/stream/ streaming assets.",
        &menu_on_rescan,
        &rt,
        &rt.rescan_action_handle);

    (void)ext->register_toggle(
        kMenuPageId,
        "Verbose Redirect Logging",
        "Log every redirected VFS file open and Layer 2 stream event to vise.log.",
        rt.verbose_log.load(std::memory_order_relaxed) ? 1 : 0,
        &menu_on_toggle_verbose,
        &rt,
        &rt.verbose_toggle_handle);

    (void)ext->register_action(
        kMenuPageId,
        "Log VFS Status & Hit Stats",
        "Write active mounts, loose overrides, stream asset stats, and hit counters to vise.log.",
        &menu_on_dump_status,
        &rt,
        &rt.status_action_handle);

    rt.menu_ext = ext;
    register_preset_menu_toggles(rt);
    refresh_vise_menu_stats(rt, true);
    log_msg(rt.host, VISE_LOG_INFO, "[vise-vfs] registered submenu inside vise-menu Extensions");
}

void detach_vise_menu(VfsRuntime& rt) noexcept {
    if (rt.menu_ext == nullptr) {
        return;
    }
    try {
        if (rt.l1_stats_handle != 0u) {
            (void)rt.menu_ext->unregister_item(rt.l1_stats_handle);
        }
        if (rt.l2_stats_handle != 0u) {
            (void)rt.menu_ext->unregister_item(rt.l2_stats_handle);
        }
        if (rt.xml_stats_handle != 0u) {
            (void)rt.menu_ext->unregister_item(rt.xml_stats_handle);
        }
        if (rt.enable_toggle_handle != 0u) {
            (void)rt.menu_ext->unregister_item(rt.enable_toggle_handle);
        }
        if (rt.stream_enable_toggle_handle != 0u) {
            (void)rt.menu_ext->unregister_item(rt.stream_enable_toggle_handle);
        }
        if (rt.rescan_action_handle != 0u) {
            (void)rt.menu_ext->unregister_item(rt.rescan_action_handle);
        }
        if (rt.verbose_toggle_handle != 0u) {
            (void)rt.menu_ext->unregister_item(rt.verbose_toggle_handle);
        }
        if (rt.status_action_handle != 0u) {
            (void)rt.menu_ext->unregister_item(rt.status_action_handle);
        }
        for (const auto& slot : rt.preset_toggles) {
            if (slot && slot->handle != 0u) {
                (void)rt.menu_ext->unregister_item(slot->handle);
            }
        }
        if (rt.submenu_handle != 0u) {
            (void)rt.menu_ext->unregister_submenu(rt.submenu_handle);
        }
    } catch (...) {
    }
    rt.l1_stats_handle = 0u;
    rt.l2_stats_handle = 0u;
    rt.xml_stats_handle = 0u;
    rt.last_l1_stats_label.clear();
    rt.last_l2_stats_label.clear();
    rt.last_xml_stats_label.clear();
    rt.enable_toggle_handle = 0u;
    rt.stream_enable_toggle_handle = 0u;
    rt.rescan_action_handle = 0u;
    rt.verbose_toggle_handle = 0u;
    rt.status_action_handle = 0u;
    rt.submenu_handle = 0u;
    rt.preset_toggles.clear();
    rt.menu_ext = nullptr;
}

void on_meta_path(const char* filename, void* user) noexcept {
    auto* rt = static_cast<VfsRuntime*>(user);
    if (rt == nullptr) {
        return;
    }
    try {
        rt->meta_tracer.observe(filename);
    } catch (...) {
    }
}

bool device_hook_wanted(const VfsRuntime& rt) {
    return rt.config.log_meta_paths || rt.index.size() > 0u || rt.patch_store.has_patches();
}

void give_up(VfsRuntime& rt, std::atomic<bool>& failed, const char* hook, const char* reason) {
    failed.store(true, std::memory_order_release);
    rt.menu_stats_dirty.store(true, std::memory_order_release);
    log_msg(rt.host, VISE_LOG_WARN, std::string("[vise-vfs] giving up on ") + hook + " after " +
            std::to_string(vise_vfs::AttachRetry::limit) + " retries (" + reason + ")");
}

// Return true only while a startup singleton is pending. Image misses and
// patch contention must wait for the bounded tick retries.
bool try_install_hook(VfsRuntime& rt, bool is_init, uint64_t retry_tick = 0) {
    std::lock_guard lock(rt.hook_install_mutex);
    if (rt.hook.installed() || rt.hook_permanently_failed.load(std::memory_order_acquire)) {
        return false;
    }
    std::string detail;
    const auto res = rt.hook.install(title_base(rt), &rt.index, &on_redirect_hit, &rt, &detail);
    const std::string readiness = std::string(vise_vfs::hook_result_name(res)) + ": " + detail;
    if (rt.last_readiness != readiness) {
        rt.last_readiness = readiness;
        const auto ms = std::chrono::duration_cast<std::chrono::milliseconds>(
                            std::chrono::steady_clock::now() - rt.startup)
                            .count();
        log_msg(rt.host, VISE_LOG_INFO,
                "[vise-vfs] startup_ms=" + std::to_string(ms) +
                    " tick=" + std::to_string(rt.tick_counter.load()) + " device check " + readiness);
    }
    if (res == vise_vfs::HookInstallResult::Installed) {
        rt.menu_stats_dirty.store(true, std::memory_order_release);
        log_msg(rt.host, VISE_LOG_INFO, "[vise-vfs] " + detail);
    } else if (res == vise_vfs::HookInstallResult::PrologueMismatch ||
               res == vise_vfs::HookInstallResult::ProtectFailed ||
               res == vise_vfs::HookInstallResult::UnsupportedPlatform) {
        rt.hook_permanently_failed.store(true, std::memory_order_release);
        rt.menu_stats_dirty.store(true, std::memory_order_release);
        log_msg(rt.host, VISE_LOG_WARN,
                std::string("[vise-vfs] hook inactive (") +
                vise_vfs::hook_result_name(res) + "): " + detail);
    } else if (retry_tick && rt.device_retry.failed(retry_tick)) {
        give_up(rt, rt.hook_permanently_failed, "fiDevice hook", vise_vfs::hook_result_name(res));
    } else if (is_init) {
        log_msg(rt.host, VISE_LOG_INFO,
                std::string("[vise-vfs] deferring fiDevice hook (") +
                vise_vfs::hook_result_name(res) + "); waiting for fiDeviceLocal");
    }
    return res == vise_vfs::HookInstallResult::LocalDeviceNotReady;
}

bool try_install_stream_hook(VfsRuntime& rt, bool is_init, uint64_t retry_tick = 0, bool early_addons = false);

// Polls for the game's local file device and RawStreamer from a background thread and attaches
// Layer 1 (GetDevice) and/or Layer 2 (RegisterStreamingFile) as soon as each exists, so startup
// common.rpf data and early RPF stream mounts are intercepted as soon as possible.
// Only poll while waiting for startup singletons in a known image. Once script
// ticks begin, the bounded tick schedule owns all further automatic attempts.
constexpr auto kAttachWatchPoll = std::chrono::milliseconds(1);
constexpr auto kAttachWatchLimit = std::chrono::minutes(10);

void attach_watcher_main(VfsRuntime* rt, bool wait_device, bool wait_stream) noexcept {
    try {
        const auto started = std::chrono::steady_clock::now();
        while (!rt->attach_watcher_stop.load(std::memory_order_acquire) &&
               rt->tick_counter.load(std::memory_order_relaxed) == 0u) {
            if (wait_device) {
                wait_device = try_install_hook(*rt, false);
                if (rt->hook.installed()) {
                    const auto ms = std::chrono::duration_cast<std::chrono::milliseconds>(
                        std::chrono::steady_clock::now() - started).count();
                    log_msg(rt->host, VISE_LOG_INFO,
                            "[vise-vfs] early-attach watcher: fiDevice hook attached " +
                            std::to_string(ms) + " ms after plugin load");
                }
            }
            if (wait_stream) {
                wait_stream = try_install_stream_hook(*rt, false);
                if (rt->stream_hook.installed()) {
                    const auto ms = std::chrono::duration_cast<std::chrono::milliseconds>(
                        std::chrono::steady_clock::now() - started).count();
                    log_msg(rt->host, VISE_LOG_INFO,
                            "[vise-vfs] early-attach watcher: stream hook attached " +
                            std::to_string(ms) + " ms after plugin load");
                }
            }
            if (!wait_device && !wait_stream) {
                break;
            }
            if (std::chrono::steady_clock::now() - started > kAttachWatchLimit) {
                log_msg(rt->host, VISE_LOG_WARN,
                        "[vise-vfs] early-attach watcher timed out, deferring to script ticks");
                break;
            }
            std::this_thread::sleep_for(kAttachWatchPoll);
        }
    } catch (...) {
    }
    rt->attach_watcher_active.store(false, std::memory_order_release);
}

void start_attach_watcher(VfsRuntime& rt, bool wait_device, bool wait_stream) noexcept {
    try {
        if ((!wait_device && !wait_stream) || rt.attach_watcher.joinable()) {
            return;
        }
        rt.attach_watcher_stop.store(false, std::memory_order_release);
        rt.attach_watcher_active.store(true, std::memory_order_release);
        rt.attach_watcher = std::thread(&attach_watcher_main, &rt, wait_device, wait_stream);
        log_msg(rt.host, VISE_LOG_INFO,
                "[vise-vfs] early-attach watcher started (polls every 1 ms for fiDeviceLocal / RawStreamer)");
    } catch (...) {
        rt.attach_watcher_active.store(false, std::memory_order_release);
        log_msg(rt.host, VISE_LOG_WARN,
                "[vise-vfs] early-attach watcher unavailable; falling back to script ticks");
    }
}

void stop_attach_watcher(VfsRuntime& rt) noexcept {
    rt.attach_watcher_stop.store(true, std::memory_order_release);
    if (rt.attach_watcher.joinable()) {
        try {
            rt.attach_watcher.join();
        } catch (...) {
        }
    }
    rt.attach_watcher_active.store(false, std::memory_order_release);
}

bool try_install_stream_hook(VfsRuntime& rt, bool is_init, uint64_t retry_tick, bool early_addons) {
    std::lock_guard lock(rt.hook_install_mutex);
    if (rt.stream_hook.installed() || rt.stream_hook_permanently_failed.load(std::memory_order_acquire)) {
        return false;
    }
    if (early_addons) {
        rt.stream_hook.register_addons_at_next_mount();
    }
    std::string detail;
    const auto res = rt.stream_hook.install(
        title_base(rt), &rt.stream_index, &on_stream_event, &rt, &detail);
    if (res == vise_vfs::StreamHookInstallResult::Installed) {
        rt.stream_sync_needed.store(true, std::memory_order_release);
        rt.menu_stats_dirty.store(true, std::memory_order_release);
        log_msg(rt.host, VISE_LOG_INFO, "[vise-vfs] [stream] " + detail);
    } else if (res == vise_vfs::StreamHookInstallResult::PrologueMismatch ||
               res == vise_vfs::StreamHookInstallResult::TrampolineAllocFailed ||
               res == vise_vfs::StreamHookInstallResult::ProtectFailed ||
               res == vise_vfs::StreamHookInstallResult::UnsupportedPlatform) {
        rt.stream_hook_permanently_failed.store(true, std::memory_order_release);
        rt.menu_stats_dirty.store(true, std::memory_order_release);
        log_msg(rt.host, VISE_LOG_WARN,
                std::string("[vise-vfs] stream hook inactive (") +
                vise_vfs::stream_hook_result_name(res) + "): " + detail);
    } else if (retry_tick && rt.stream_retry.failed(retry_tick)) {
        give_up(rt, rt.stream_hook_permanently_failed, "stream hook", vise_vfs::stream_hook_result_name(res));
    } else if (is_init) {
        log_msg(rt.host, VISE_LOG_INFO,
                std::string("[vise-vfs] deferring stream hook (") +
                vise_vfs::stream_hook_result_name(res) + "); waiting for RawStreamer");
    }
    return res == vise_vfs::StreamHookInstallResult::RawStreamerNotReady;
}

#if defined(_WIN32) && !defined(PENGVIN_NATIVE)
// Private mount / settings probes. A matching control file consumes tick 1 so
// the title thread can publish the relative device before later retries.
bool consume_private_startup_controls(VfsRuntime& rt, uint64_t tick) {
    if (tick != 1u) {
        return false;
    }
    wchar_t source[1024]{};
    auto n = GetEnvironmentVariableW(L"VISE_PRIVATE_XML_CONTROL", source, 1024);
    const bool shared = n != 0;
    if (!shared) {
        n = GetEnvironmentVariableW(L"VISE_PRIVATE_MOUNT_CONTROL", source, 1024);
    }
    if (n > 0u && n < 1024u) {
        using namespace vise_vfs;
        try {
            std::ifstream input(std::filesystem::path(source), std::ios::binary);
            char bytes[1896]{};
            input.read(bytes, sizeof bytes);
            auto image = title_base(rt);
            ProviderSession guard;
            if (image && input.eof() && input.gcount() == (shared ? 1895 : 48) &&
                guard.begin_publication()) {
                NativeProbe1021 backend(image, nullptr);
                Phase2Probe<NativeProbe1021> probe{
                    guard, backend, std::string(bytes, static_cast<std::size_t>(input.gcount()))};
                log_msg(rt.host, VISE_LOG_INFO,
                        "mount control script tick, constructing relative device");
                auto error = backend.publish_control(shared);
                guard.finish_publication(error == nullptr);
                auto result = error != nullptr ? ProbeResult::unavailable
                                                : (shared ? probe.xml_control() : probe.published_control());
                if (shared && result == ProbeResult::passed) {
                    auto lease = guard.acquire();
                    const auto root = std::filesystem::path(source).parent_path().parent_path();
                    for (const char* name : {"forge_kestrel.zft", "forge_kestrel_hi.zft", "forge_kestrel_mid.zft"}) {
                        const auto ref = root / "sdk_example" / name;
                        const auto path = std::string("common:/sdk_example/") + name;
                        std::ifstream input_zft(ref, std::ios::binary);
                        char header[16]{};
                        std::error_code ec;
                        const auto size = std::filesystem::file_size(ref, ec);
                        const bool match = lease && !ec && input_zft.read(header, sizeof header) &&
                                           backend.resource_matches(path.c_str(), header,
                                                                    static_cast<std::uint64_t>(size));
                        const auto msg = path + (match ? " native descriptor matches " : " descriptor failed ") +
                                         std::to_string(size);
                        log_msg(rt.host, match ? VISE_LOG_INFO : VISE_LOG_WARN, msg);
                    }
                }
                guard.stop_acquisitions();
                char line[180]{};
                std::snprintf(line, sizeof line,
                              "%s mount=%s device=%p thread=%lu result=%d expected=%d drained=%d",
                              shared ? "common XML" : "visetest",
                              error != nullptr ? error : "published", backend.provider(),
                              static_cast<unsigned long>(GetCurrentThreadId()),
                              static_cast<int>(result), static_cast<int>(input.gcount()),
                              static_cast<int>(guard.adapter_drained()));
                log_msg(rt.host, VISE_LOG_INFO, line);
            } else {
                log_msg(rt.host, VISE_LOG_WARN,
                        "mount control requires verified image and matching reference size");
            }
        } catch (...) {
            log_msg(rt.host, VISE_LOG_WARN, "visetest control failed");
        }
        return true;
    }

    // Borrow the title-owned settings mount only during a live script tick.
    n = GetEnvironmentVariableW(L"VISE_SETTINGS_CONTROL", source, 1024);
    if (n > 0u && n < 1024u) {
        try {
            using namespace vise_vfs;
            std::ifstream input(std::filesystem::path(source), std::ios::binary);
            char bytes[129]{};
            input.read(bytes, sizeof bytes);
            const auto count = input.gcount();
            auto image = title_base(rt);
            ProviderSession guard;
            if (image && input.eof() && count > 0 && guard.begin_publication()) {
                NativeProbe1021 backend(image, reinterpret_cast<void*>(image + 0x74533e0u));
                Phase2Probe<NativeProbe1021> probe{
                    guard, backend, std::string(bytes, static_cast<std::size_t>(count))};
                guard.finish_publication(true);
                auto result = probe.settings_control();
                if (result == ProbeResult::passed) {
                    auto lease = guard.acquire();
                    auto ref = std::filesystem::path(source).parent_path() / "forge_kestrel.zft";
                    std::ifstream zft(ref, std::ios::binary);
                    char header[16]{};
                    if (lease && zft.read(header, 16)) {
                        std::error_code ec;
                        const auto size = std::filesystem::file_size(ref, ec);
                        log_msg(rt.host, VISE_LOG_INFO,
                                !ec && backend.settings_resource(header, static_cast<std::uint64_t>(size))
                                    ? "settings ZFT header/version/length match"
                                    : "settings ZFT mismatch");
                    }
                }
                guard.stop_acquisitions();
                char msg[128]{};
                std::snprintf(msg, sizeof msg, "settings control result=%d expected=%d drained=%d",
                              static_cast<int>(result), static_cast<int>(count),
                              static_cast<int>(guard.adapter_drained()));
                log_msg(rt.host, VISE_LOG_INFO, msg);
            } else {
                log_msg(rt.host, VISE_LOG_WARN, "settings control unavailable");
            }
        } catch (...) {
            log_msg(rt.host, VISE_LOG_WARN, "settings control failed");
        }
    }
    return false;
}
#endif

void VISE_CALL on_tick(void* user, double /*dt_seconds*/) {
    auto* rt = static_cast<VfsRuntime*>(user);
    if (rt == nullptr) {
        return;
    }
    const uint64_t tick = rt->tick_counter.fetch_add(1u, std::memory_order_acq_rel) + 1u;

#if defined(_WIN32) && !defined(PENGVIN_NATIVE)
    if (consume_private_startup_controls(*rt, tick)) {
        return;
    }
#endif

    if (!rt->attach_watcher_active.load(std::memory_order_acquire)) {
        const bool device = !rt->hook.installed() && !rt->hook_permanently_failed &&
                            rt->device_retry.due(tick) && device_hook_wanted(*rt);
        const bool stream = !rt->stream_hook.installed() && !rt->stream_hook_permanently_failed &&
                            rt->stream_retry.due(tick) && rt->stream_index.size() > 0u;
        if ((device || stream) && !title_base(*rt)) {
            // Core may have matched since startup. Never repeat a failed walk.
            cache_host_image(*rt);
        }
        if (device) {
            try_install_hook(*rt, false, tick);
        }
        if (stream) {
            try_install_stream_hook(*rt, false, tick);
        }
    }

    if (!rt->menu_ext && rt->menu_retry.due(tick)) {
        std::lock_guard rescan_lock(rt->rescan_mutex);
        try_attach_vise_menu(*rt);
        if (!rt->menu_ext && rt->menu_retry.failed(tick)) {
            log_msg(rt->host, VISE_LOG_INFO, "[vise-vfs] optional vise-menu extension unavailable, stopping retries");
        }
    }

    if (rt->rescan_requested.exchange(false, std::memory_order_acq_rel)) {
        std::lock_guard rescan_lock(rt->rescan_mutex);
        {
            std::lock_guard lock(rt->logged_hits_mutex);
            rt->logged_first_hits.clear();
            rt->logged_map_types_hits.clear();
        }
        rt->last_map_types_not_ready.clear();
        const auto pkg_roots = collect_package_vfs_roots(*rt);
        const auto override_roots = combine_override_roots(*rt, pkg_roots.overrides);
        rt->pkg_patch_roots = combine_patch_roots(*rt, pkg_roots.patches);
        rt->pkg_stream_roots = merge_tables(*rt, pkg_roots, "hot-rescan");
        const auto st = rt->index.scan(
            rt->mods_dir, rt->config.max_files, rt->config.allow_rpf_overrides, override_roots);
        format_scan_summary(*rt, st, "hot-rescan");
        scan_xml_patches(*rt, rt->pkg_patch_roots);
        rt->presets_menu_dirty.store(false, std::memory_order_release);
        register_preset_menu_toggles(*rt);
        if (device_hook_wanted(*rt) && !rt->hook.installed() &&
            !rt->hook_permanently_failed.load(std::memory_order_acquire) &&
            !rt->attach_watcher_active.load(std::memory_order_acquire)) {
            try_install_hook(*rt, false);
        }

        rt->stream_rescan_pending = true;
        rt->menu_stats_dirty.store(true, std::memory_order_release);
    }

    if (rt->presets_menu_dirty.exchange(false, std::memory_order_acq_rel)) {
        std::lock_guard rescan_lock(rt->rescan_mutex);
        register_preset_menu_toggles(*rt);
    }

    if (rt->early_needs_waiting.load(std::memory_order_acquire)) {
        std::lock_guard rescan_lock(rt->rescan_mutex);
        rt->early_needs_waiting.store(false, std::memory_order_release);
        load_stream_needs(*rt, rt->early_needs);
        rt->early_needs = {};
    }

    // Defer a rescan if the mount thread is using this generation for native
    // registration. The mount thread never waits for filesystem scanning.
    if (rt->stream_rescan_pending) {
        std::lock_guard rescan_lock(rt->rescan_mutex);
        const auto sync = rt->stream_index.try_sync();
        if (sync) {
            g_anim_catalog.reset();
            const auto stream_st = rt->stream_index.scan(
                rt->stream_dir, rt->config.max_files, rt->pkg_stream_roots);
            format_stream_scan_summary(*rt, stream_st, "hot-rescan stream");
            load_stream_needs(*rt, stream_st);
            if (stream_st.file_count > 0u && !rt->stream_hook.installed() &&
                !rt->stream_hook_permanently_failed.load(std::memory_order_acquire) &&
                !rt->attach_watcher_active.load(std::memory_order_acquire)) {
                try_install_stream_hook(*rt, false);
            }
            rt->stream_rescan_pending = false;
            rt->stream_sync_needed.store(true, std::memory_order_release);
            rt->menu_stats_dirty.store(true, std::memory_order_release);
        }
    }

    // Reconcile pending/bound Layer 2 stream overrides & add-ons safely on the title thread
    if (rt->stream_hook.installed() && rt->stream_index.enabled()) {
        const bool forced_sync = rt->stream_sync_needed.exchange(false, std::memory_order_acq_rel);
        const bool map_types_retry = !rt->last_map_types_not_ready.empty() && ((tick % 15u) == 0u);
        const bool periodic_sync = ((tick % 60u) == 0u);
        if (forced_sync || map_types_retry || periodic_sync) {
            const auto sc = rt->stream_index.state_counts();
            if (sc.pending > 0u || sc.bound_to_raw > 0u || sc.pending_map_types > 0u) {
                const auto sync_res = rt->stream_hook.sync_pending_on_main_thread();
                if (sync_res.contended) {
                    // A mount thread held the sync guard; retry on the very next title tick.
                    rt->stream_sync_needed.store(true, std::memory_order_release);
                } else {
                    log_stream_sync_summary(*rt, sync_res);
                    const auto after = rt->stream_index.state_counts();
                    if (sync_res.not_ready > 0u && after.pending_map_types > 0u) {
                        const std::string reason =
                            (sync_res.map_types_not_ready_reason != nullptr &&
                             sync_res.map_types_not_ready_reason[0] != '\0')
                                ? std::string(sync_res.map_types_not_ready_reason)
                                : std::string("MapTypesStore / CStreaming not ready yet");
                        if (rt->last_map_types_not_ready != reason) {
                            rt->last_map_types_not_ready = reason;
                            log_msg(rt->host, VISE_LOG_INFO,
                                    "[vise-vfs] [stream] MapTypesStore request deferred (" +
                                        reason + "; pending=" +
                                        std::to_string(after.pending_map_types) + "), retrying");
                        }
                    } else if (after.pending_map_types == 0u) {
                        rt->last_map_types_not_ready.clear();
                    }
                    rt->menu_stats_dirty.store(true, std::memory_order_release);
                }
            } else {
                rt->last_map_types_not_ready.clear();
            }
        }
    }

    // Textures of `.needs` lists follow their stream files' slots, four times a second at 60 fps.
    if (rt->needs.lists() > 0u && rt->stream_hook.installed() && (tick % 15u) == 0u) {
        std::vector<std::string> lines;
        rt->stream_hook.update_needed_textures(rt->needs, lines);
        for (const auto& line : lines) {
            log_msg(rt->host, VISE_LOG_INFO, "[vise-vfs] [needs] " + line);
        }
    }

    if (rt->menu_ext != nullptr &&
        (rt->menu_stats_dirty.exchange(false, std::memory_order_acq_rel) || (tick % 60u) == 0u)) {
        refresh_vise_menu_stats(*rt, false);
    }

    if (rt->status_dump_requested.exchange(false, std::memory_order_acq_rel)) {
        log_status_snapshot(*rt);
    }
    if (rt->config.log_meta_paths) {
        try {
            rt->meta_tracer.flush_if_due(false);
        } catch (...) {
        }
    }
    log_streaming_pool_headroom_once(*rt);
    publish_anim_catalog(*rt);
}

bool stop_runtime(std::unique_ptr<VfsRuntime> rt, const vise_host_api_v1* host,
                  bool log_status = false) noexcept {
    return vise_vfs::shutdown_runtime(std::move(rt), [host, log_status](VfsRuntime& runtime) {
        stop_attach_watcher(runtime);
        runtime.hook.set_meta_path_observer(false, nullptr, nullptr);
        g_anim_catalog.reset();
        {
            std::lock_guard lock(runtime.hook_log_mutex);
            runtime.hook_log_enabled = false;
        }
        detach_vise_menu(runtime);
        if (host != nullptr && vise_handle_valid(runtime.tick_handle)) {
            vise::Host(host).unregister_tick(runtime.tick_handle);
            runtime.tick_handle = {};
        }
        if (log_status && (runtime.hook.installed() || runtime.stream_hook.installed())) {
            try {
                log_status_snapshot(runtime);
            } catch (...) {
            }
        }
        {
            std::vector<std::string> lines;
            runtime.stream_hook.release_needed_textures(runtime.needs, lines);
            for (const auto& line : lines) {
                log_msg(host, VISE_LOG_WARN, "[vise-vfs] [needs] " + line);
            }
        }
        const bool stream_drained = runtime.stream_hook.uninstall();
        const bool device_drained = runtime.hook.uninstall();
        if (runtime.config.log_meta_paths) {
            try {
                runtime.meta_tracer.flush_if_due(true);
            } catch (...) {
            }
        }
        return stream_drained && device_drained;
    });
}

} // namespace

VISE_PLUGIN_ENTRY(const vise_host_api_v1* host, vise_plugin_info_v1* info) {
    std::unique_ptr<VfsRuntime> rt;
    try {
        {
            std::lock_guard lifetime(lifecycle_mutex);
            if (g_rt != nullptr) {
                return VISE_ERR_ALREADY_REGISTERED;
            }
        }
        vise::Host api(host);
        if (const auto st = api.check(); st != VISE_OK) {
            return st;
        }
        if (const auto st = vise::fill_info(info, "vise-vfs", "0.1.0", "VISE"); st != VISE_OK) {
            return st;
        }

        rt = std::make_unique<VfsRuntime>();
        rt->host = host;
        cache_host_image(*rt);
        rt->plugin_dir = current_module_dir();
        rt->base_dir = resolve_base_dir(rt->plugin_dir);

        // Load optional vise-vfs.ini from base_dir or plugin_dir
        bool found_cfg = false;
        rt->config = vise_vfs::load_config_file(rt->base_dir / "vise-vfs.ini", &found_cfg);
        if (!found_cfg) {
            rt->config = vise_vfs::load_config_file(rt->plugin_dir / "vise-vfs.ini", &found_cfg);
        }

        const std::filesystem::path mods_rel = utf8_to_path(rt->config.mods_dir);
        rt->mods_dir = mods_rel.is_absolute() ? mods_rel : (rt->base_dir / mods_rel);

        const std::filesystem::path stream_rel = utf8_to_path(rt->config.stream_dir);
        rt->stream_dir = stream_rel.is_absolute() ? stream_rel : (rt->base_dir / stream_rel);

        // WingVIn: the mods folder is the one place players use.
        if (const auto mods = vise::mod_package::wingvin_mods_folder(rt->base_dir); !mods.empty()) {
            if (rt->config.mods_dir == vise_vfs::VfsConfig{}.mods_dir)
                rt->mods_dir = mods;
            if (rt->config.stream_dir == vise_vfs::VfsConfig{}.stream_dir)
                rt->stream_dir = mods / "stream";
        }

        const std::filesystem::path packages_rel = utf8_to_path(rt->config.packages_dir);
#if !defined(_WIN32) || defined(PENGVIN_NATIVE)
        const std::filesystem::path pkg_base =
            !vise_vfs::platform::data_dir().empty() ? vise_vfs::platform::data_dir() : rt->base_dir;
        rt->packages_dir = packages_rel.is_absolute() ? packages_rel : (pkg_base / packages_rel);
        if (rt->config.packages_dir == vise_vfs::VfsConfig{}.packages_dir)
            rt->packages_dir = vise::mod_package::packages_in(pkg_base);
#else
        rt->packages_dir = packages_rel.is_absolute() ? packages_rel : (rt->base_dir / packages_rel);
#endif

        rt->index.set_enabled(rt->config.enabled);
        rt->stream_index.set_enabled(rt->config.enable_stream_overrides);
        rt->verbose_log.store(rt->config.log_redirects, std::memory_order_relaxed);
        rt->log_first_hits.store(rt->config.log_first_hits, std::memory_order_relaxed);
        if (rt->config.log_meta_paths) {
            rt->meta_tracer.set_output(rt->base_dir / "vise-vfs-paths.txt");
            rt->hook.set_meta_path_observer(true, &on_meta_path, rt.get());
            log_msg(rt->host, VISE_LOG_INFO,
                    "[vise-vfs] tuning-path tracer on; unique virtual paths -> vise-vfs-paths.txt");
        }

        const auto pkg_roots = collect_package_vfs_roots(*rt);
        rt->pkg_patch_roots = pkg_roots.patches;
        rt->pkg_stream_roots = merge_tables(*rt, pkg_roots, "initial scan");

        const auto scan_stats = rt->index.scan(
            rt->mods_dir, rt->config.max_files, rt->config.allow_rpf_overrides, pkg_roots.overrides);
        format_scan_summary(*rt, scan_stats, "initial scan");
        scan_xml_patches(*rt, rt->pkg_patch_roots);

        const auto stream_stats = rt->stream_index.scan(
            rt->stream_dir, rt->config.max_files, rt->pkg_stream_roots);
        format_stream_scan_summary(*rt, stream_stats, "initial stream scan");
        load_stream_needs(*rt, stream_stats);

        bool wait_device = false;
        bool wait_stream = false;
        if (device_hook_wanted(*rt)) {
            wait_device = try_install_hook(*rt, true);
        } else {
            log_msg(rt->host, VISE_LOG_INFO,
                    "[vise-vfs] standby: 0 loose overrides (fiDevice hook stays unpatched for zero I/O overhead until Rescan)");
        }
        if (stream_stats.file_count > 0u) {
            rt->stream_hook.register_addons_at_next_mount();
            wait_stream = try_install_stream_hook(*rt, true);
        } else {
            log_msg(rt->host, VISE_LOG_INFO,
                    "[vise-vfs] standby: 0 stream assets (RawStreamer hook stays unpatched until Rescan)");
        }
        try_attach_vise_menu(*rt);

        const auto tick_status = api.register_tick(&on_tick, rt.get(), &rt->tick_handle);
        if (tick_status != VISE_OK) {
            (void)stop_runtime(std::move(rt), host);
            return tick_status;
        }

        {
            std::lock_guard lifetime(lifecycle_mutex);
            if (g_rt != nullptr) {
                (void)stop_runtime(std::move(rt), host);
                return VISE_ERR_ALREADY_REGISTERED;
            }
            g_rt = rt.release();
            start_attach_watcher(*g_rt, wait_device, wait_stream);
        }
        return VISE_OK;
    } catch (...) {
        (void)stop_runtime(std::move(rt), host);
        return VISE_ERR_INTERNAL;
    }
}

VISE_PLUGIN_SHUTDOWN(const vise_host_api_v1* host) {
    try {
        std::unique_ptr<VfsRuntime> rt;
        const vise_host_api_v1* active_host = host;
        {
            std::lock_guard lifetime(lifecycle_mutex);
            if (g_rt == nullptr) {
                return;
            }
            if (active_host == nullptr) {
                active_host = g_rt->host;
            }
            rt.reset(std::exchange(g_rt, nullptr));
        }
        const bool freed = stop_runtime(std::move(rt), active_host, true);
        if (freed) {
            log_msg(active_host, VISE_LOG_INFO, "[vise-vfs] unloaded cleanly");
        } else {
            log_msg(active_host, VISE_LOG_WARN,
                    "[vise-vfs] hook retirement did not complete; runtime kept alive");
        }
    } catch (...) {
    }
}

#if defined(_WIN32) && !defined(PENGVIN_NATIVE) // PengVIn: no core startup lease calls it there
// Private 1.0.2.1 development entry. Independent of the public v1 global
// resolver barrier. Called under the core startup lease, before script ticks.
// No override installation, file readback, script callbacks or VISE logging.
extern "C" VISE_PLUGIN_EXPORT int VISE_CALL
vise_vfs_private_mount_1021(std::uintptr_t image) noexcept {
    if (image == 0u) {
        return 0;
    }
    vise_vfs::NativeProbe1021 native(image, nullptr);
    if (native.publish_control(true) != nullptr) {
        return 0;
    }
    wchar_t opt[2]{};
    if (GetEnvironmentVariableW(L"VISE_PRIVATE_EARLY_FRAGMENTS", opt, 2) == 1 && opt[0] == L'1') {
        const bool registered = vise_vfs::register_startup_fragments_1021(image, native.provider());
        std::fprintf(stderr, "VISE_EARLY_FRAGMENTS complete=%d\n", static_cast<int>(registered));
    }
    return 1;
}
#endif

namespace {

// PengVIn: synchronously indexes overrides/stream assets registered during mods::load (before
// script ticks start) and arms the early-attach watcher so fiDevice / RawStreamer hooks catch
// startup audio banks and early RPF mounts. Caller holds `lifecycle_mutex`.
void rescan_before_first_tick(VfsRuntime& rt) {
    std::lock_guard rescan_lock(rt.rescan_mutex);
    if (rt.tick_counter.load(std::memory_order_acquire) != 0u) {
        rt.rescan_requested.store(true, std::memory_order_release);
        return;
    }

    stop_attach_watcher(rt);
    bool stream_scanned = false;
    try {
        {
            std::lock_guard lock(rt.logged_hits_mutex);
            rt.logged_first_hits.clear();
            rt.logged_map_types_hits.clear();
        }

        const auto pkg_roots = collect_package_vfs_roots(rt);
        const auto override_roots = combine_override_roots(rt, pkg_roots.overrides);
        rt.pkg_patch_roots = combine_patch_roots(rt, pkg_roots.patches);
        rt.pkg_stream_roots = pkg_roots.stream;

        const auto st = rt.index.scan(
            rt.mods_dir, rt.config.max_files, rt.config.allow_rpf_overrides, override_roots);
        format_scan_summary(rt, st, "early rescan");
        scan_xml_patches(rt, rt.pkg_patch_roots);
        rt.presets_menu_dirty.store(true, std::memory_order_release);

        if (const auto sync = rt.stream_index.try_sync()) {
            g_anim_catalog.reset();
            const auto stream_st = rt.stream_index.scan(
                rt.stream_dir, rt.config.max_files, rt.pkg_stream_roots);
            format_stream_scan_summary(rt, stream_st, "early stream rescan");
            rt.early_needs = stream_st;
            rt.early_needs_waiting.store(true, std::memory_order_release);
            stream_scanned = true;
            rt.stream_sync_needed.store(true, std::memory_order_release);
        } else {
            rt.rescan_requested.store(true, std::memory_order_release);
        }
    } catch (...) {
        log_msg(rt.host, VISE_LOG_WARN, "[vise-vfs] early rescan failed; restarting early-attach watcher");
        rt.rescan_requested.store(true, std::memory_order_release);
    }

    bool wait_device = false;
    if (device_hook_wanted(rt) && !rt.hook.installed() &&
        !rt.hook_permanently_failed.load(std::memory_order_acquire)) {
        wait_device = try_install_hook(rt, true);
    }

    bool wait_stream = false;
    if (rt.stream_index.size() > 0u && !rt.stream_hook.installed() &&
        !rt.stream_hook_permanently_failed.load(std::memory_order_acquire)) {
        wait_stream = try_install_stream_hook(rt, true, 0u, stream_scanned);
    }

    rt.menu_stats_dirty.store(true, std::memory_order_release);
    if (rt.tick_counter.load(std::memory_order_acquire) == 0u) {
        start_attach_watcher(rt, wait_device, wait_stream);
    }
}

} // namespace

extern "C" bool vise_vfs_register_override_root(const char* dir) noexcept {
    if (dir == nullptr || *dir == '\0') {
        return false;
    }
    try {
        std::lock_guard lifetime(lifecycle_mutex);
        if (g_rt == nullptr) {
            return false;
        }
        const std::filesystem::path raw = utf8_to_path(dir);
        std::error_code ec;
        if (std::filesystem::is_symlink(raw, ec) && !ec) {
            return false;
        }
        ec.clear();
        if (!std::filesystem::is_directory(raw, ec) || ec) {
            return false;
        }
        ec.clear();
        const std::filesystem::path canon = std::filesystem::weakly_canonical(raw, ec);
        const std::filesystem::path stored = ec ? raw.lexically_normal() : canon;

        std::lock_guard lock(g_rt->registered_roots_mutex);
        if (std::find(g_rt->registered_override_roots.begin(),
                      g_rt->registered_override_roots.end(),
                      stored) != g_rt->registered_override_roots.end()) {
            return false;
        }
        g_rt->registered_override_roots.push_back(stored);
        return true;
    } catch (...) {
        return false;
    }
}

extern "C" void vise_vfs_request_rescan(void) noexcept {
    try {
        std::lock_guard lifetime(lifecycle_mutex);
        if (g_rt == nullptr) {
            return;
        }
        if (g_rt->tick_counter.load(std::memory_order_acquire) == 0u) {
            rescan_before_first_tick(*g_rt);
            return;
        }
        g_rt->rescan_requested.store(true, std::memory_order_release);
    } catch (...) {
    }
}

extern "C" VISE_PLUGIN_EXPORT vise_vfs_startup_result VISE_CALL
vise_vfs_on_filesystem_ready_v1(void) {
    try {
        std::lock_guard lifetime(lifecycle_mutex);
        if (g_rt == nullptr) {
            return VISE_VFS_NO_RUNTIME;
        }
        if (!g_rt->index.has_active_overrides()) {
            return VISE_VFS_NO_OVERRIDES;
        }
        try_install_hook(*g_rt, false);
        return g_rt->hook.installed() ? VISE_VFS_ACTIVE : VISE_VFS_UNAVAILABLE;
    } catch (...) {
        return VISE_VFS_UNAVAILABLE;
    }
}

extern "C" VISE_PLUGIN_EXPORT const vise_vfs_startup_api_v1* VISE_CALL
vise_vfs_query_startup_v1(void) {
    static const vise_vfs_startup_api_v1 api{
        sizeof(vise_vfs_startup_api_v1), 1u, &vise_vfs_on_filesystem_ready_v1};
    return &api;
}
