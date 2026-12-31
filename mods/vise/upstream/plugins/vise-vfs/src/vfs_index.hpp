#pragma once

#include <algorithm>
#include <array>
#include <atomic>
#include <cctype>
#include <cstdint>
#include <cstdio>
#include <filesystem>
#include <limits>
#include <mutex>
#include <set>
#include <shared_mutex>
#include <string>
#include <string_view>
#include <system_error>
#include <unordered_map>
#include <utility>
#include <vector>

#if !defined(_WIN32) || defined(PENGVIN_NATIVE)
#include "vfs_platform.hpp" // PengVIn port
#endif

namespace vise_vfs {

// VI 1.0.2.1 fiDeviceLocal::FixName copies into a 256-byte UTF-8 stack
// buffer (255 characters + NUL). Flag any local override path longer than this
// so modders get an immediate diagnostic instead of silent truncation.
inline constexpr std::size_t kRageLocalMaxPathBytes = 250u;

namespace vfs_detail {

inline constexpr char to_lower_ascii_char(char ch) noexcept {
    return (ch >= 'A' && ch <= 'Z') ? static_cast<char>(ch + ('a' - 'A')) : ch;
}

inline bool has_control_chars(std::string_view sv) noexcept {
    for (const char ch : sv) {
        const unsigned char c = static_cast<unsigned char>(ch);
        if (c < 0x20u || c == 0x7Fu) {
            return true;
        }
    }
    return false;
}

inline bool has_parent_traversal_segment(std::string_view sv) noexcept {
    std::size_t pos = 0u;
    while (pos < sv.size()) {
        std::size_t sep = sv.find_first_of("/\\", pos);
        if (sep == std::string_view::npos) {
            sep = sv.size();
        }
        if (sv.substr(pos, sep - pos) == "..") {
            return true;
        }
        pos = (sep < sv.size()) ? (sep + 1u) : sv.size();
    }
    return false;
}

inline bool is_path_within_root(const std::filesystem::path& candidate,
                                const std::filesystem::path& canonical_root) {
    if (canonical_root.empty()) {
        return false;
    }
    std::error_code ec;
    const std::filesystem::path canon_cand = std::filesystem::weakly_canonical(candidate, ec);
    if (ec) {
        return false;
    }
    auto root_it = canonical_root.begin();
    auto root_end = canonical_root.end();
    if (root_it != root_end) {
        auto last = root_end;
        --last;
        if (last != root_it && last->empty()) {
            root_end = last;
        }
    }
    auto cand_it = canon_cand.begin();
    for (; root_it != root_end; ++root_it, ++cand_it) {
        if (cand_it == canon_cand.end() || *cand_it != *root_it) {
            return false;
        }
    }
    return true;
}

inline void add_bytes_saturating(std::uintmax_t& total, std::uintmax_t delta) noexcept {
    constexpr auto kMax = std::numeric_limits<std::uintmax_t>::max();
    total = (delta > kMax - total) ? kMax : (total + delta);
}

} // namespace vfs_detail

struct ScanStats {
    std::size_t file_count = 0u;
    std::size_t mount_count = 0u;
    std::size_t skipped_symlinks = 0u;
    std::size_t skipped_long_paths = 0u;
    std::size_t skipped_invalid_paths = 0u;
    std::size_t skipped_rpf_files = 0u;
    std::size_t skipped_case_collisions = 0u;
    std::uintmax_t total_bytes = 0u;
    bool root_exists = false;
    bool hit_file_limit = false;
    std::vector<std::string> mounts;
    // "key kept 'winner' skipped 'loser'" — first sorted path wins.
    std::vector<std::string> case_collisions;
};

struct VfsCounters {
    uint64_t lookups_total = 0u;
    uint64_t redirect_hits = 0u;
    uint64_t device_calls_rewritten = 0u;
};

// Formats a concise Layer 1 live status label (<= 80 chars) for the vise-menu Extensions submenu.
[[nodiscard]] inline std::string format_layer1_menu_status(const ScanStats& st,
                                                           const VfsCounters& cnt,
                                                           bool hook_active,
                                                           bool hook_failed,
                                                           bool enabled) {
    const char* hook_str = hook_active ? "active" : (hook_failed ? "failed" : "deferred");
    char buf[128]{};
    if (!enabled) {
        std::snprintf(buf, sizeof(buf),
                      "L1 Loose: OFF (%s) | %zu files, %zu mounts",
                      hook_str, st.file_count, st.mount_count);
    } else if (cnt.redirect_hits > 0u) {
        std::snprintf(buf, sizeof(buf),
                      "L1 Loose: %s | %zu files, %zu mounts (%llu hits)",
                      hook_str, st.file_count, st.mount_count,
                      static_cast<unsigned long long>(cnt.redirect_hits));
    } else {
        std::snprintf(buf, sizeof(buf),
                      "L1 Loose: %s | %zu files, %zu mounts",
                      hook_str, st.file_count, st.mount_count);
    }
    return std::string(buf);
}

// Normalizes a RAGE virtual path (e.g. "COMMON:\\data\\handling.meta",
// "common:/data//handling.meta", "g:\\common.rpf") into a canonical lowercase
// lookup key of the form "<mount>:/<subpath>".
//
// Returns false if the path is empty, lacks a valid "<mount>:" prefix,
// contains control characters / NUL bytes, or attempts ".." directory traversal.
inline bool normalize_vfs_path(std::string_view raw, std::string& out_key) {
    out_key.clear();
    if (raw.empty() || raw.size() > 1024u) {
        return false;
    }

    // Locate the mount delimiter ':' (e.g. "common:/...", "platform:/...", "g:/...")
    const std::size_t colon = raw.find(':');
    if (colon == std::string_view::npos || colon == 0u || colon > 64u) {
        return false;
    }

    // Validate mount name: alphanumeric, '_', '-', '.' only (no slashes, spaces, '.' or '..')
    const std::string_view mount_sv = raw.substr(0u, colon);
    if (mount_sv == "." || mount_sv == "..") {
        return false;
    }
    for (const char ch : mount_sv) {
        const unsigned char c = static_cast<unsigned char>(ch);
        const bool ok = (c >= 'a' && c <= 'z') || (c >= 'A' && c <= 'Z') ||
                        (c >= '0' && c <= '9') || c == '_' || c == '-' || c == '.';
        if (!ok) {
            return false;
        }
    }

    out_key.reserve(raw.size() + 2u);
    for (const char ch : mount_sv) {
        out_key.push_back(vfs_detail::to_lower_ascii_char(ch));
    }
    out_key.push_back(':');
    out_key.push_back('/');

    std::string_view rest = raw.substr(colon + 1u);
    // Strip leading slashes after ':'
    while (!rest.empty() && (rest.front() == '/' || rest.front() == '\\')) {
        rest.remove_prefix(1u);
    }
    if (rest.empty()) {
        out_key.clear();
        return false;
    }

    // Process path segments, rejecting traversal ("..") and control characters
    bool first_seg = true;
    std::size_t i = 0u;
    while (i < rest.size()) {
        while (i < rest.size() && (rest[i] == '/' || rest[i] == '\\')) {
            ++i;
        }
        if (i >= rest.size()) {
            break;
        }
        std::size_t seg_start = i;
        while (i < rest.size() && rest[i] != '/' && rest[i] != '\\') {
            const unsigned char c = static_cast<unsigned char>(rest[i]);
            if (c < 0x20u || c == 0x7Fu || c == ':') {
                out_key.clear();
                return false;
            }
            ++i;
        }
        const std::string_view seg = rest.substr(seg_start, i - seg_start);
        if (seg == ".") {
            continue;
        }
        if (seg == "..") {
            out_key.clear();
            return false;
        }
        if (!first_seg) {
            out_key.push_back('/');
        }
        first_seg = false;
        for (const char ch : seg) {
            out_key.push_back(vfs_detail::to_lower_ascii_char(ch));
        }
    }

    if (first_seg) {
        out_key.clear();
        return false;
    }
    return true;
}

// Maps a relative filesystem path inside `mods/` into its canonical VFS key:
//   mods/common/data/handling.meta   ->  common:/data/handling.meta
//   mods/platform/levels/a/b.ymap    ->  platform:/levels/a/b.ymap
//   mods/g/common.rpf                ->  g:/common.rpf
//
// Files placed directly in `mods/` without a mount subfolder (e.g. mods/README.txt)
// return false and are safely ignored.
inline bool relative_disk_path_to_vfs_key(const std::filesystem::path& rel_path,
                                          std::string& out_key,
                                          std::string* out_mount = nullptr) {
    out_key.clear();
    if (out_mount != nullptr) {
        out_mount->clear();
    }

    std::vector<std::string> parts;
    for (const auto& part : rel_path) {
        const auto u8 = part.u8string();
        std::string s(reinterpret_cast<const char*>(u8.data()), u8.size());
        if (s.empty() || s == "." || s == "/" || s == "\\") {
            continue;
        }
        if (s == "..") {
            return false;
        }
        parts.push_back(std::move(s));
    }

    // Need at least <mount>/<filename>
    if (parts.size() < 2u) {
        return false;
    }

    std::string raw;
    raw.reserve(128u);
    raw.append(parts[0u]);
    raw.append(":/");
    for (std::size_t i = 1u; i < parts.size(); ++i) {
        if (i > 1u) {
            raw.push_back('/');
        }
        raw.append(parts[i]);
    }

    if (!normalize_vfs_path(raw, out_key)) {
        return false;
    }
    if (out_mount != nullptr) {
        const std::size_t colon = out_key.find(':');
        if (colon != std::string::npos) {
            out_mount->assign(out_key.substr(0u, colon));
        }
    }
    return true;
}

[[nodiscard]] inline bool layer1_filename_is_patch(std::string_view filename) noexcept {
    std::size_t n = filename.size();
    constexpr std::string_view kSuffix = ".vpatch.json";
    if (n < kSuffix.size()) {
        return false;
    }
    for (std::size_t i = 0u; i < kSuffix.size(); ++i) {
        const char ch = vfs_detail::to_lower_ascii_char(filename[n - kSuffix.size() + i]);
        if (ch != kSuffix[i]) {
            return false;
        }
    }
    return true;
}

// Top-level `.vise_cache`, `stream`, `textures`, and any directory named
// `patches` or `.disabled` at any depth are not Layer 1 mounts. Names such as
// `patchday.meta` or `my_patches_list.xml` are ordinary files and are not skipped here.
[[nodiscard]] inline bool layer1_skip_directory(std::string_view dir_name_lower, int depth) noexcept {
    if (dir_name_lower == "patches" || dir_name_lower == ".disabled") {
        return true;
    }
    if (depth == 0 && (dir_name_lower == "stream" || dir_name_lower == "textures" ||
                       dir_name_lower == ".vise_cache")) {
        return true;
    }
    return false;
}

// WingVIn: the mods folder holds whole mods beside the loose files, so only the title's own mounts count there.
[[nodiscard]] inline bool title_mount(std::string_view name) noexcept {
    for (const std::string_view mount : {"common", "commoncrc", "platform", "platformcrc", "update", "audio", "g"}) {
        if (name == mount) {
            return true;
        }
    }
    return name.starts_with("x64") || name.starts_with("dlc");
}

inline bool is_rpf_extension(std::string_view vfs_key) noexcept {
    if (vfs_key.size() < 4u) {
        return false;
    }
    const std::size_t n = vfs_key.size();
    return vfs_key[n - 4u] == '.' &&
           vfs_detail::to_lower_ascii_char(vfs_key[n - 3u]) == 'r' &&
           vfs_detail::to_lower_ascii_char(vfs_key[n - 2u]) == 'p' &&
           vfs_detail::to_lower_ascii_char(vfs_key[n - 1u]) == 'f';
}

class VfsIndex {
public:
    VfsIndex() = default;

    void set_enabled(bool enabled) noexcept {
        enabled_.store(enabled, std::memory_order_release);
    }

    [[nodiscard]] bool enabled() const noexcept {
        return enabled_.load(std::memory_order_acquire);
    }

    [[nodiscard]] VfsCounters counters() const noexcept {
        VfsCounters out{};
        out.lookups_total = lookups_total_.load(std::memory_order_relaxed);
        out.redirect_hits = redirect_hits_.load(std::memory_order_relaxed);
        out.device_calls_rewritten = device_calls_rewritten_.load(std::memory_order_relaxed);
        return out;
    }

    void record_device_rewrite() noexcept {
        device_calls_rewritten_.fetch_add(1u, std::memory_order_relaxed);
    }

    void reset_counters() noexcept {
        lookups_total_.store(0u, std::memory_order_relaxed);
        redirect_hits_.store(0u, std::memory_order_relaxed);
        device_calls_rewritten_.store(0u, std::memory_order_relaxed);
    }

    // Scans `mods_root` (loose overrides win) followed by `extra_roots`
    // (e.g. active `packages/<id>/overrides/` in `(load_order, id)` order),
    // and atomically swaps the live override map.
    // Safe to call concurrently with game I/O threads (hot-rescan).
    ScanStats scan(const std::filesystem::path& mods_root,
                   std::size_t max_files = 65536u,
                   bool allow_rpf_overrides = true,
                   const std::vector<std::filesystem::path>& extra_roots = {}) {
        ScanStats stats{};
        struct ScannedFile {
            std::string key;
            std::string mount;
            std::string utf8_local;
            std::string host_utf8;
            std::uintmax_t file_size = 0u;
            std::size_t root_order = 0u;
        };
        std::vector<ScannedFile> candidates;
        std::unordered_map<std::string, std::string> next_map;
        std::unordered_map<std::string, std::string> loose_next;
        std::set<std::string> mount_set;

        std::error_code primary_ec;
        const std::filesystem::path abs_primary = std::filesystem::weakly_canonical(mods_root, primary_ec);
        const std::filesystem::path primary_root = primary_ec ? mods_root : abs_primary;

        std::error_code mods_ec;
        const bool whole_mods = std::filesystem::is_directory(primary_root / ".pengvin", mods_ec);

        auto scan_one_root = [&](const std::filesystem::path& raw_root, std::size_t root_order, bool is_extra) {
            std::error_code ec;
            if (is_extra && std::filesystem::is_symlink(raw_root, ec) && !ec) {
                ++stats.skipped_symlinks;
                return;
            }
            ec.clear();
            const std::filesystem::path abs_root = std::filesystem::weakly_canonical(raw_root, ec);
            const std::filesystem::path scan_root = ec ? raw_root : abs_root;
            ec.clear();
            if (!std::filesystem::exists(scan_root, ec) || ec ||
                !std::filesystem::is_directory(scan_root, ec) || ec) {
                return;
            }
            stats.root_exists = true;

            std::filesystem::recursive_directory_iterator it(
                scan_root,
                std::filesystem::directory_options::skip_permission_denied,
                ec);
            const std::filesystem::recursive_directory_iterator end{};

            while (!ec && it != end) {
                const auto& entry = *it;
                std::error_code entry_ec;

                if (entry.is_symlink(entry_ec) && !entry_ec) {
                    ++stats.skipped_symlinks;
                    it.disable_recursion_pending();
                    it.increment(ec);
                    continue;
                }

                if (entry.is_directory(entry_ec) && !entry_ec) {
                    const auto u8_name = entry.path().filename().u8string();
                    std::string dir_name(
                        reinterpret_cast<const char*>(u8_name.data()), u8_name.size());
                    for (char& ch : dir_name) {
                        ch = vfs_detail::to_lower_ascii_char(ch);
                    }
                    if (layer1_skip_directory(dir_name, it.depth()) ||
                        (whole_mods && !is_extra && it.depth() == 0 && !title_mount(dir_name))) {
                        it.disable_recursion_pending();
                        it.increment(ec);
                        continue;
                    }
#if !defined(_WIN32) || defined(PENGVIN_NATIVE)
                    if (!is_extra && it.depth() == 0 && dir_name == "textures") {
                        // PengVIn: vise-textures' folder (mods/textures/*.dgtex, src/lib.rs stages other mods'
                        // there too). They are no mount's files, and must not bring in the fiDevice hook.
                        it.disable_recursion_pending();
                        it.increment(ec);
                        continue;
                    }
#endif
                }

                if (entry.is_regular_file(entry_ec) && !entry_ec) {
                    if (candidates.size() >= max_files) {
                        stats.hit_file_limit = true;
                        break;
                    }

                    const std::filesystem::path full_path = entry.path();
                    if (!vfs_detail::is_path_within_root(full_path, scan_root)) {
                        ++stats.skipped_symlinks;
                        it.increment(ec);
                        continue;
                    }
                    std::error_code rel_ec;
                    const std::filesystem::path rel = std::filesystem::relative(full_path, scan_root, rel_ec);
                    if (rel_ec || rel.empty()) {
                        ++stats.skipped_invalid_paths;
                        it.increment(ec);
                        continue;
                    }

                    std::string key;
                    std::string mount;
                    if (!relative_disk_path_to_vfs_key(rel, key, &mount)) {
                        // Files directly in root (like README.txt) are skipped silently
                        it.increment(ec);
                        continue;
                    }

                    if (mount == "stream") {
                        // Reserved exclusively for Layer 2 StreamIndex (mods/stream/*).
                        it.increment(ec);
                        continue;
                    }

                    if (!allow_rpf_overrides && is_rpf_extension(key)) {
                        ++stats.skipped_rpf_files;
                        it.increment(ec);
                        continue;
                    }

                    const auto u8_name = full_path.filename().u8string();
                    const std::string_view file_name(
                        reinterpret_cast<const char*>(u8_name.data()), u8_name.size());
                    if (layer1_filename_is_patch(file_name)) {
                        it.increment(ec);
                        continue;
                    }

                    const auto u8_full = full_path.u8string();
                    std::string utf8_local(
                        reinterpret_cast<const char*>(u8_full.data()), u8_full.size());
                    std::string host_utf8 = utf8_local;
#if !defined(_WIN32) || defined(PENGVIN_NATIVE)
                    // PengVIn: fiDeviceLocal opens the file by the path the title sees it at.
                    if (!platform::to_title_path(utf8_local)) {
                        ++stats.skipped_invalid_paths;
                        it.increment(ec);
                        continue;
                    }
#endif

                    if (utf8_local.size() > kRageLocalMaxPathBytes) {
                        ++stats.skipped_long_paths;
                        it.increment(ec);
                        continue;
                    }

                    std::error_code size_ec;
                    const auto fsize = entry.file_size(size_ec);
                    const std::uintmax_t valid_size = size_ec ? 0u : fsize;

                    candidates.push_back(ScannedFile{
                        std::move(key),
                        std::move(mount),
                        std::move(utf8_local),
                        std::move(host_utf8),
                        valid_size,
                        root_order,
                    });
                }

                it.increment(ec);
                if (ec) {
                    ec.clear();
                    break;
                }
            }
        };

        scan_one_root(mods_root, 0u, false);
        for (std::size_t i = 0u; i < extra_roots.size() && !stats.hit_file_limit; ++i) {
            scan_one_root(extra_roots[i], i + 1u, true);
        }

        if (!stats.root_exists) {
            std::unique_lock lock(mutex_);
            overrides_.clear();
            loose_bases_.clear();
            has_overrides_.store(false, std::memory_order_release);
            last_stats_ = stats;
            mods_root_ = primary_root;
            return stats;
        }

        // Deterministic ordering: loose `mods/` wins over packages, earlier packages
        // win over later packages, and lexicographically first path breaks ties inside a root.
        std::sort(candidates.begin(), candidates.end(),
                  [](const ScannedFile& a, const ScannedFile& b) {
                      if (a.root_order != b.root_order) {
                          return a.root_order < b.root_order;
                      }
                      return a.utf8_local < b.utf8_local;
                  });

        for (auto& c : candidates) {
            const auto existing = next_map.find(c.key);
            if (existing != next_map.end()) {
                ++stats.skipped_case_collisions;
                if (stats.case_collisions.size() < 32u) {
                    std::string note;
                    note.reserve(c.key.size() + existing->second.size() + c.utf8_local.size() + 24u);
                    note.append(c.key);
                    note.append(" kept '");
                    note.append(existing->second);
                    note.append("' skipped '");
                    note.append(c.utf8_local);
                    note.push_back('\'');
                    stats.case_collisions.push_back(std::move(note));
                }
                continue;
            }
            const auto [it_ins, inserted] = next_map.emplace(c.key, std::move(c.utf8_local));
            if (inserted) {
                loose_next.emplace(std::move(c.key), std::move(c.host_utf8));
            }
            (void)it_ins;
            if (inserted) {
                vfs_detail::add_bytes_saturating(stats.total_bytes, c.file_size);
                if (!c.mount.empty()) {
                    mount_set.insert(std::move(c.mount));
                }
            }
        }

        stats.file_count = next_map.size();
        stats.mount_count = mount_set.size();
        stats.mounts.assign(mount_set.begin(), mount_set.end());

        {
            std::unique_lock lock(mutex_);
            overrides_ = std::move(next_map);
            loose_bases_ = std::move(loose_next);
            has_overrides_.store(!overrides_.empty(), std::memory_order_release);
            last_stats_ = stats;
            mods_root_ = primary_root;
        }
        return stats;
    }

    // Registers a single synthetic mapping (useful for unit tests and tools).
    bool insert_override(std::string_view vfs_path, std::string local_utf8_path) {
        std::string key;
        if (!normalize_vfs_path(vfs_path, key)) {
            return false;
        }
        if (local_utf8_path.empty() ||
            local_utf8_path.size() > kRageLocalMaxPathBytes ||
            vfs_detail::has_control_chars(local_utf8_path) ||
            vfs_detail::has_parent_traversal_segment(local_utf8_path)) {
            return false;
        }
        std::string mount;
        const std::size_t colon = key.find(':');
        if (colon != std::string::npos) {
            mount = key.substr(0u, colon);
        }
        std::unique_lock lock(mutex_);
        overrides_[std::move(key)] = std::move(local_utf8_path);
        has_overrides_.store(true, std::memory_order_release);
        last_stats_.file_count = overrides_.size();
        if (!mount.empty() &&
            std::find(last_stats_.mounts.begin(), last_stats_.mounts.end(), mount) ==
                last_stats_.mounts.end()) {
            last_stats_.mounts.push_back(std::move(mount));
            std::sort(last_stats_.mounts.begin(), last_stats_.mounts.end());
            last_stats_.mount_count = last_stats_.mounts.size();
        }
        return true;
    }

    // Disk path captured by the last scan for this virtual path. Cache publishes
    // via insert_override replace the live override and leave this base intact.
    [[nodiscard]] bool loose_override_path(std::string_view vfs_path, std::string& out_local_path) const {
        out_local_path.clear();
        thread_local std::string scratch_key;
        if (!normalize_vfs_path(vfs_path, scratch_key)) {
            return false;
        }
        std::shared_lock lock(mutex_);
        const auto it = loose_bases_.find(scratch_key);
        if (it == loose_bases_.end()) {
            return false;
        }
        out_local_path = it->second;
        return true;
    }

    // Lock-free zero-allocation fast check for hot fiDevice::GetDevice callers.
    [[nodiscard]] bool has_active_overrides() const noexcept {
        return enabled_.load(std::memory_order_relaxed) &&
               has_overrides_.load(std::memory_order_relaxed);
    }

    // Fast path checked inside hooked fiDevice::GetDevice(filename, readOnly).
    // Returns true if `vfs_path` has a registered loose override and VFS is enabled.
    [[nodiscard]] bool has_override(std::string_view vfs_path,
                                    bool count_lookup = true) const {
        if (!enabled_.load(std::memory_order_acquire) ||
            !has_overrides_.load(std::memory_order_acquire)) {
            return false;
        }
        if (count_lookup) {
            lookups_total_.fetch_add(1u, std::memory_order_relaxed);
        }
        thread_local std::string scratch_key;
        if (!normalize_vfs_path(vfs_path, scratch_key)) {
            return false;
        }
        std::shared_lock lock(mutex_);
        if (overrides_.empty()) {
            return false;
        }
        const bool found = (overrides_.find(scratch_key) != overrides_.end());
        if (found && count_lookup) {
            redirect_hits_.fetch_add(1u, std::memory_order_relaxed);
        }
        return found;
    }

    // Resolves `vfs_path` into `out_local_path`. Returns true if redirected.
    [[nodiscard]] bool resolve(std::string_view vfs_path,
                               std::string& out_local_path) const {
        if (!enabled_.load(std::memory_order_acquire) ||
            !has_overrides_.load(std::memory_order_acquire)) {
            return false;
        }
        thread_local std::string scratch_key;
        if (!normalize_vfs_path(vfs_path, scratch_key)) {
            return false;
        }
        std::shared_lock lock(mutex_);
        const auto it = overrides_.find(scratch_key);
        if (it == overrides_.end()) {
            return false;
        }
        out_local_path = it->second;
        return true;
    }

    [[nodiscard]] ScanStats stats() const {
        std::shared_lock lock(mutex_);
        return last_stats_;
    }

    [[nodiscard]] std::filesystem::path mods_root() const {
        std::shared_lock lock(mutex_);
        return mods_root_;
    }

    [[nodiscard]] std::size_t size() const {
        std::shared_lock lock(mutex_);
        return overrides_.size();
    }

private:
    mutable std::shared_mutex mutex_{};
    std::unordered_map<std::string, std::string> overrides_{};
    std::unordered_map<std::string, std::string> loose_bases_{};
    ScanStats last_stats_{};
    std::filesystem::path mods_root_{};
    std::atomic<bool> enabled_{true};
    std::atomic<bool> has_overrides_{false};
    mutable std::atomic<uint64_t> lookups_total_{0u};
    mutable std::atomic<uint64_t> redirect_hits_{0u};
    mutable std::atomic<uint64_t> device_calls_rewritten_{0u};
};

// ---------------------------------------------------------------------------
// Portable RAGE9 fiDevice vtable specification (81 slots, VI 1.0.2.1)
//
// Binary-verified against game_scarlett_master.exe 1.0.2.1:
//   - fiDevice::GetDevice thunk : RVA 0x00968480 (16 bytes -> jmp 0x00968490)
//   - fiDevice::GetDevice body  : RVA 0x00968490
//   - fiDevice::GetDeviceImpl   : RVA 0x028C8EC0
//   - fiDeviceLocal::sm_Instance: RVA 0x078F5EB0 (vtable RVA 0x062FDAE0)
//   - fiDeviceRelative vtable   : RVA 0x062FC810
// ---------------------------------------------------------------------------
inline constexpr std::size_t kFiDeviceVtableSlotCount = 81u;

namespace fi_slot {
inline constexpr std::size_t kDestructor      = 0u;   // +0x000
inline constexpr std::size_t kOpenEx          = 1u;   // +0x008
inline constexpr std::size_t kOpen            = 4u;   // +0x020 (delegates to slot 1)
inline constexpr std::size_t kOpenBulk        = 5u;   // +0x028
inline constexpr std::size_t kOpenBulkDrm     = 6u;   // +0x030 (delegates to slot 5)
inline constexpr std::size_t kCreateBulk      = 7u;   // +0x038
inline constexpr std::size_t kCreateEx        = 8u;   // +0x040
inline constexpr std::size_t kCreate          = 9u;   // +0x048 (delegates to slot 8)
// Cursor read of an ordinary Open handle. Historical names kept for SDK compatibility.
inline constexpr std::size_t kReadSequential  = 10u;  // +0x050
inline constexpr std::size_t kReadBulk        = kReadSequential;
inline constexpr std::size_t kReadFull        = 11u;  // +0x058 (delegates to Open/Read)
inline constexpr std::size_t kRead            = 12u;  // +0x060, offset-based
inline constexpr std::size_t kWriteBulk       = 13u;  // +0x068
inline constexpr std::size_t kWrite           = 14u;  // +0x070
inline constexpr std::size_t kSeek            = 15u;  // +0x078
inline constexpr std::size_t kSeek64          = 16u;  // +0x080
inline constexpr std::size_t kClose           = 17u;  // +0x088
inline constexpr std::size_t kCloseBulk       = 18u;  // +0x090
inline constexpr std::size_t kSize            = 19u;  // +0x098
inline constexpr std::size_t kSize64          = 20u;  // +0x0A0
inline constexpr std::size_t kDelete          = 23u;  // +0x0B8
inline constexpr std::size_t kRename          = 24u;  // +0x0C0
inline constexpr std::size_t kMakeDirectory   = 26u;  // +0x0D0
inline constexpr std::size_t kUnmakeDirectory = 27u;  // +0x0D8
inline constexpr std::size_t kDiskFreeSpace   = 28u;  // +0x0E0
inline constexpr std::size_t kGetFileSize     = 31u;  // +0x0F8
inline constexpr std::size_t kGetFileTime     = 33u;  // +0x108
inline constexpr std::size_t kSetFileTime     = 34u;  // +0x110
inline constexpr std::size_t kFindFileBeginEx = 35u;  // +0x118
inline constexpr std::size_t kFindFileBegin   = 36u;  // +0x120
inline constexpr std::size_t kFindFileNext    = 37u;  // +0x128
inline constexpr std::size_t kFindFileEnd     = 38u;  // +0x130
inline constexpr std::size_t kFixRelativeName = 40u;  // +0x140
inline constexpr std::size_t kGetAttributes   = 45u;  // +0x168
inline constexpr std::size_t kSetAttributes   = 46u;  // +0x170
inline constexpr std::size_t kGetResourceInfo = 53u;  // +0x1A8 (calls GetFileSize+OpenBulk)
inline constexpr std::size_t kGetDebugName    = 62u;  // +0x1F0
} // namespace fi_slot

// Portable mockable fiDevice object used by both the live Win64 hook and
// cross-platform unit tests to verify vtable cloning and path rewriting.
struct FiDeviceObject {
    void** vtable = nullptr;
};

} // namespace vise_vfs
