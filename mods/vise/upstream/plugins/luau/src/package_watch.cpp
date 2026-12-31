#include "package_watch.hpp"

#include "directory_watch.hpp"

#include <vise/mod_package.hpp>

#include <algorithm>
#include <cmath>
#include <cstdint>
#include <fstream>
#include <functional>
#include <limits>
#include <system_error>
#include <utility>

#ifdef _WIN32
#ifndef WIN32_LEAN_AND_MEAN
#  define WIN32_LEAN_AND_MEAN
#endif
#ifndef NOMINMAX
#  define NOMINMAX
#endif
#include <windows.h>
#endif

namespace vise::luau {

namespace {

constexpr double poll_seconds = 0.25;
constexpr std::size_t max_entry_path_bytes = 1024u;

enum class WatchSignal { Quiet, Dirty, Overflow, Absent };

struct Notice {
    std::string package_id;
    std::string relative;
    std::uint32_t action = 0;
};

std::filesystem::path utf8_path(std::string_view utf8)
{
    std::u8string bytes;
    bytes.reserve(utf8.size());
    for (unsigned char ch : utf8)
        bytes.push_back(static_cast<char8_t>(ch));
    return std::filesystem::path(bytes);
}

std::string path_text(const std::filesystem::path& path)
{
    const std::u8string text = path.u8string();
    return std::string(reinterpret_cast<const char*>(text.data()), text.size());
}

std::string generic_text(const std::filesystem::path& path)
{
    const std::u8string text = path.generic_u8string();
    return std::string(reinterpret_cast<const char*>(text.data()), text.size());
}

bool same_text(std::string_view lhs, std::string_view rhs) noexcept
{
    if (lhs.size() != rhs.size())
        return false;
    for (std::size_t i = 0u; i < lhs.size(); ++i) {
#ifdef _WIN32
        const auto fold = [](unsigned char ch) noexcept {
            return ch >= 'A' && ch <= 'Z' ? static_cast<char>(ch - 'A' + 'a') : static_cast<char>(ch);
        };
        if (fold(static_cast<unsigned char>(lhs[i])) != fold(static_cast<unsigned char>(rhs[i])))
            return false;
#else
        if (lhs[i] != rhs[i])
            return false;
#endif
    }
    return true;
}

bool status_is_reparse(const std::filesystem::file_status& status) noexcept
{
    if (std::filesystem::is_symlink(status))
        return true;
#if defined(_MSC_VER)
    // Mount points. Other NT reparse tags are not a distinct file_type.
    return status.type() == std::filesystem::file_type::junction;
#else
    return false;
#endif
}

bool is_plain_directory(const std::filesystem::path& path) noexcept
{
    std::error_code ec;
    const auto status = std::filesystem::symlink_status(path, ec);
    return !ec && !status_is_reparse(status) && std::filesystem::is_directory(status);
}

bool is_plain_file(const std::filesystem::path& path) noexcept
{
    std::error_code ec;
    const auto status = std::filesystem::symlink_status(path, ec);
    return !ec && !status_is_reparse(status) && std::filesystem::is_regular_file(status);
}

bool plain_regular_status(const std::filesystem::file_status& status) noexcept
{
    return !status_is_reparse(status) && std::filesystem::is_regular_file(status);
}

std::string lowercase_extension(const std::filesystem::path& file)
{
    const std::u8string ext = file.extension().u8string();
    std::string out(reinterpret_cast<const char*>(ext.data()), ext.size());
    for (char& c : out) {
        if (c >= 'A' && c <= 'Z')
            c = static_cast<char>(c - 'A' + 'a');
    }
    return out;
}

std::string relative_of(const std::filesystem::path& root, const std::filesystem::path& target)
{
    const std::string text = generic_text(target.lexically_relative(root));
    if (text.empty() || text == ".")
        return ".";
    return text;
}

// Reads at most `limit + 1` bytes. The caller already rejected links.
bool read_regular_prefix(const std::filesystem::path& file, std::size_t limit, std::string& out)
{
    out.clear();
    const std::size_t cap = limit == std::numeric_limits<std::size_t>::max() ? limit : limit + 1u;
    std::ifstream in(file, std::ios::binary);
    if (!in)
        return false;
    char buffer[64u * 1024u];
    while (out.size() < cap) {
        const std::size_t want = std::min<std::size_t>(cap - out.size(), sizeof(buffer));
        in.read(buffer, static_cast<std::streamsize>(want));
        const auto count = static_cast<std::size_t>(in.gcount());
        if (count != 0u)
            out.append(buffer, count);
        if (in.bad())
            return false;
        if (count < want)
            break;
    }
    return true;
}

std::size_t module_version_hash(const std::string& module_source, std::size_t limit)
{
    std::size_t version = std::hash<std::string>{}(module_source);
    if (module_source.size() > limit)
        version ^= static_cast<std::size_t>(module_source.size()) + 0x9e3779b97f4a7c15ull;
    return version;
}

bool is_windows_path_prefix(std::string_view path) noexcept
{
    if (path.size() >= 2u && path[1] == ':')
        return true;
    return path.size() >= 2u &&
           ((path[0] == '\\' && path[1] == '\\') || (path[0] == '/' && path[1] == '/'));
}

bool split_relative_segments(std::string_view text, std::vector<std::string_view>& out)
{
    out.clear();
    std::size_t pos = 0u;
    while (pos <= text.size()) {
        const std::size_t slash = text.find('/', pos);
        const std::string_view segment =
            slash == std::string_view::npos ? text.substr(pos) : text.substr(pos, slash - pos);
        if (segment.empty() || segment == "." || segment == "..")
            return false;
        out.push_back(segment);
        if (slash == std::string_view::npos)
            break;
        pos = slash + 1u;
    }
    return !out.empty();
}

bool plain_contained_file(const std::filesystem::path& root,
                          const std::vector<std::string_view>& segments,
                          std::filesystem::path& target)
{
    if (!is_plain_directory(root))
        return false;
    std::filesystem::path current = root;
    for (std::size_t i = 0; i < segments.size(); ++i) {
        current /= utf8_path(segments[i]);
        if (i + 1u == segments.size()) {
            if (!is_plain_file(current))
                return false;
        } else if (!is_plain_directory(current)) {
            return false;
        }
    }
    target = std::move(current);
    return true;
}

bool contained_under(const std::filesystem::path& root, const std::filesystem::path& target)
{
    std::error_code ec;
    const std::filesystem::path canonical_root = std::filesystem::weakly_canonical(root, ec);
    if (ec || canonical_root.empty())
        return false;
    const std::filesystem::path canonical_target = std::filesystem::weakly_canonical(target, ec);
    if (ec || canonical_target.empty() || canonical_target == canonical_root)
        return false;
    const std::filesystem::path rel = std::filesystem::relative(canonical_target, canonical_root, ec);
    if (ec || rel.empty() || rel.is_absolute())
        return false;
    for (const auto& part : rel) {
        if (part == "..")
            return false;
    }
    return true;
}

bool is_asset_subsystem_relative(std::string_view relative) noexcept
{
    if (relative.empty())
        return false;
    const auto slash = relative.find('/');
    const std::string_view top =
        slash == std::string_view::npos ? relative : relative.substr(0u, slash);
    return vise::mod_package::is_asset_subsystem_dir(top);
}

std::optional<PackageInfo> package_info_from(const vise::mod_package::PackageManifest& manifest,
                                             const std::filesystem::path& package_root,
                                             std::string& error)
{
    PackageInfo package;
    package.id = manifest.id;
    package.name = manifest.name;
    package.version = manifest.version;
    package.entry = manifest.entry;
    package.load_order = static_cast<int>(manifest.load_order);

    std::error_code ec;
    package.root = std::filesystem::weakly_canonical(package_root, ec);
    if (ec || package.root.empty()) {
        error = "the package folder cannot be resolved";
        return std::nullopt;
    }
    return package;
}

#ifdef _WIN32
struct DirectoryChangeWatch {
    HANDLE directory = INVALID_HANDLE_VALUE;
    HANDLE event = nullptr;
    OVERLAPPED overlapped{};
    static constexpr DWORD buffer_bytes = 64u * 1024u;
    alignas(sizeof(DWORD)) unsigned char buffer[buffer_bytes]{};
    bool pending = false;
    std::filesystem::path watched;

    ~DirectoryChangeWatch() { close(); }

    DirectoryChangeWatch() = default;
    DirectoryChangeWatch(const DirectoryChangeWatch&) = delete;
    DirectoryChangeWatch& operator=(const DirectoryChangeWatch&) = delete;

    void close() noexcept
    {
        if (directory != INVALID_HANDLE_VALUE) {
            if (pending)
                ::CancelIoEx(directory, &overlapped);
            ::CloseHandle(directory);
            directory = INVALID_HANDLE_VALUE;
        }
        if (event != nullptr) {
            ::CloseHandle(event);
            event = nullptr;
        }
        pending = false;
        watched.clear();
    }

    bool armed() const noexcept { return pending && directory != INVALID_HANDLE_VALUE; }

    bool issue() noexcept
    {
        ::ResetEvent(event);
        overlapped = {};
        overlapped.hEvent = event;
        const BOOL ok = ::ReadDirectoryChangesW(
            directory, buffer, buffer_bytes, TRUE,
            FILE_NOTIFY_CHANGE_FILE_NAME | FILE_NOTIFY_CHANGE_DIR_NAME |
                FILE_NOTIFY_CHANGE_ATTRIBUTES | FILE_NOTIFY_CHANGE_SIZE |
                FILE_NOTIFY_CHANGE_LAST_WRITE | FILE_NOTIFY_CHANGE_CREATION,
            nullptr, &overlapped, nullptr);
        pending = ok == TRUE;
        return pending;
    }

    bool arm(const std::filesystem::path& path)
    {
        if (armed() && watched == path)
            return true;
        close();
        directory = ::CreateFileW(path.c_str(), FILE_LIST_DIRECTORY,
                                  FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE, nullptr,
                                  OPEN_EXISTING, FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OVERLAPPED,
                                  nullptr);
        if (directory == INVALID_HANDLE_VALUE)
            return false;
        event = ::CreateEventW(nullptr, TRUE, FALSE, nullptr);
        if (event == nullptr) {
            close();
            return false;
        }
        watched = path;
        if (!issue()) {
            close();
            return false;
        }
        return true;
    }

    WatchSignal consume(std::vector<Notice>& notices)
    {
        notices.clear();
        if (!armed())
            return WatchSignal::Absent;
        DWORD bytes = 0;
        const BOOL ok = ::GetOverlappedResult(directory, &overlapped, &bytes, FALSE);
        if (!ok) {
            const DWORD err = ::GetLastError();
            if (err == ERROR_IO_INCOMPLETE)
                return WatchSignal::Quiet;
            if (err == ERROR_NOTIFY_ENUM_DIR) {
                if (!issue())
                    close();
                return WatchSignal::Overflow;
            }
            close();
            return WatchSignal::Absent;
        }
        WatchSignal signal = WatchSignal::Dirty;
        if (bytes == 0u) {
            signal = WatchSignal::Overflow;
        } else {
            std::size_t offset = 0u;
            while (offset + sizeof(FILE_NOTIFY_INFORMATION) <= static_cast<std::size_t>(bytes)) {
                const auto* info = reinterpret_cast<const FILE_NOTIFY_INFORMATION*>(buffer + offset);
                const std::size_t name_bytes = info->FileNameLength;
                const std::size_t name_at = offset + offsetof(FILE_NOTIFY_INFORMATION, FileName);
                if (name_bytes > bytes || name_at > bytes || name_at + name_bytes > bytes)
                    break;
                const std::wstring wide(info->FileName, name_bytes / sizeof(wchar_t));
                std::string generic = generic_text(std::filesystem::path(wide));
                for (char& ch : generic) {
                    if (ch == '\\')
                        ch = '/';
                }
                Notice notice;
                const auto slash = generic.find('/');
                if (slash == std::string::npos) {
                    notice.package_id = generic;
                } else {
                    notice.package_id = generic.substr(0u, slash);
                    notice.relative = generic.substr(slash + 1u);
                }
                notice.action = info->Action;
                notices.push_back(std::move(notice));
                if (info->NextEntryOffset == 0u)
                    break;
                if (info->NextEntryOffset > bytes - offset) {
                    signal = WatchSignal::Overflow;
                    break;
                }
                offset += info->NextEntryOffset;
            }
        }
        if (!issue()) {
            close();
            return WatchSignal::Absent;
        }
        return signal;
    }
};
#else
struct DirectoryChangeWatch {
    bool arm(const std::filesystem::path&) { return false; }
    bool armed() const noexcept { return false; }
    WatchSignal consume(std::vector<Notice>& notices)
    {
        notices.clear();
        return WatchSignal::Absent;
    }
    void close() noexcept {}
};
#endif

struct FileMeta {
    std::uintmax_t file_size = 0;
    std::filesystem::file_time_type mtime{};
    bool ok = false;
};

FileMeta file_meta(const std::filesystem::path& path)
{
    FileMeta meta;
    std::error_code ec;
    const auto status = std::filesystem::symlink_status(path, ec);
    if (ec || !plain_regular_status(status))
        return meta;
    const std::filesystem::directory_entry entry(path, ec);
    if (ec)
        return meta;
    meta.file_size = entry.file_size(ec);
    if (ec)
        return meta;
    meta.mtime = entry.last_write_time(ec);
    if (ec)
        return meta;
    meta.ok = true;
    return meta;
}

} // namespace

struct PackageWatch::PackageWatchState {
    struct FileStamp {
        std::string relative;
        std::string module_key;
        bool entry = false;
        std::uintmax_t file_size = 0;
        std::filesystem::file_time_type last_write_time{};
    };
    struct DirStamp {
        std::string relative;
        std::filesystem::file_time_type mtime{};
    };
    struct PackageCache {
        PackageState state{};
        bool complete = true;
        bool over_caps = false;
        std::string cap_error;
        bool valid = false;
        std::vector<FileStamp> files;
        std::vector<DirStamp> dirs;
    };

    std::map<std::u8string, PackageCache> caches;
    std::vector<Notice> notices;
    WatchSignal signal = WatchSignal::Absent;
    DirectoryChangeWatch watch;

    static const FileStamp* find_stamp(const PackageCache& cache, const std::string& relative)
    {
        for (const auto& file : cache.files) {
            if (same_text(file.relative, relative))
                return &file;
        }
        return nullptr;
    }

    static bool cache_in_grace(const PackageCache& cache)
    {
        if (!cache.complete)
            return false;
        for (const auto& file : cache.files) {
            if (metadata_within_grace(file.last_write_time))
                return true;
        }
        return false;
    }

    static void remember_dir(PackageCache& cache, const std::filesystem::path& root,
                             const std::filesystem::path& dir)
    {
        std::error_code ec;
        const auto mtime = std::filesystem::last_write_time(dir, ec);
        if (ec)
            return;
        const std::string relative = relative_of(root, dir);
        for (auto& existing : cache.dirs) {
            if (same_text(existing.relative, relative)) {
                existing.mtime = mtime;
                return;
            }
        }
        DirStamp stamp;
        stamp.relative = relative;
        stamp.mtime = mtime;
        cache.dirs.push_back(std::move(stamp));
    }

    static void store_dirs(
        PackageCache& cache, const std::filesystem::path& root,
        const std::vector<std::pair<std::filesystem::path, std::filesystem::file_time_type>>& dirs)
    {
        if (dirs.empty())
            return;
        cache.dirs.clear();
        cache.dirs.reserve(dirs.size());
        for (const auto& dir : dirs) {
            DirStamp stamp;
            stamp.relative = relative_of(root, dir.first);
            stamp.mtime = dir.second;
            cache.dirs.push_back(std::move(stamp));
        }
    }
};

PackageWatch::~PackageWatch() = default;
PackageWatch::PackageWatch(PackageWatch&&) noexcept = default;
PackageWatch& PackageWatch::operator=(PackageWatch&&) noexcept = default;

std::u8string PackageWatch::identity(const PackageInfo& package)
{
    std::u8string out;
    out.reserve(package.id.size() + 1u + package.entry.size());
    for (char c : package.id)
        out.push_back(static_cast<char8_t>(c));
    out.push_back(u8'/');
    for (char c : package.entry)
        out.push_back(static_cast<char8_t>(c));
    return out;
}

std::optional<PackageInfo> load_package_manifest(const std::filesystem::path& package_root,
                                                 std::string& error)
{
    error.clear();
    if (!is_plain_directory(package_root)) {
        error = "the package folder is missing or is a symlink";
        return std::nullopt;
    }
    const auto result = vise::mod_package::load_package_manifest(package_root);
    if (!result.valid) {
        error = result.detail.empty() ? std::string(vise::mod_package::manifest_issue_name(result.issue))
                                      : result.detail;
        return std::nullopt;
    }
    if (result.manifest.entry.empty()) {
        error = "package '" + result.manifest.id + "' has no Luau entry";
        return std::nullopt;
    }
    return package_info_from(result.manifest, package_root, error);
}

std::vector<PackageInfo> discover_packages(const std::filesystem::path& packages_dir,
                                          const std::function<void(std::string_view)>& log)
{
    std::vector<PackageInfo> found;
    if (!is_plain_directory(packages_dir))
        return found;

    const auto scan = vise::mod_package::scan_packages(packages_dir);
    const auto report_skip = [&log](std::string_view id, std::string_view detail) {
        if (!log)
            return;
        const std::string prefix = "package '" + std::string(id) + "': ";
        if (detail.starts_with(prefix))
            detail.remove_prefix(prefix.size());
        log("Luau package '" + std::string(id) + "' skipped: " + std::string(detail));
    };

    for (const auto& entry : scan.invalid) {
        if (entry.disabled)
            continue;
        report_skip(entry.id, entry.error);
    }

    found.reserve(scan.active.size());
    for (const auto& entry : scan.active) {
        if (entry.manifest.entry.empty())
            continue;
        std::string error;
        auto package = package_info_from(entry.manifest, entry.root, error);
        if (!package) {
            report_skip(entry.id, error);
            continue;
        }
        found.push_back(std::move(*package));
    }
    return found;
}

std::optional<std::filesystem::path> resolve_package_asset(const PackageInfo& package,
                                                          std::string_view relative_path) noexcept
{
    try {
        if (relative_path.empty() || relative_path.size() > max_entry_path_bytes ||
            relative_path.find('\0') != std::string_view::npos ||
            relative_path.find('\\') != std::string_view::npos || relative_path.front() == '/' ||
            is_windows_path_prefix(relative_path)) {
            return std::nullopt;
        }
        std::vector<std::string_view> segments;
        if (!split_relative_segments(relative_path, segments) || segments.front() != "assets")
            return std::nullopt;
        std::filesystem::path target;
        if (!plain_contained_file(package.root, segments, target) ||
            !contained_under(package.root, target)) {
            return std::nullopt;
        }
        return target;
    } catch (...) {
        return std::nullopt;
    }
}

PackageWatch::PackageWatch(std::filesystem::path packages_dir, std::size_t max_source_bytes, Log log)
    : directory_(std::move(packages_dir)),
      max_source_bytes_(std::clamp(max_source_bytes, min_max_source_bytes, upper_max_source_bytes)),
      log_(std::move(log)),
      state_(std::make_unique<PackageWatchState>())
{
    packages_ = discover_packages(directory_, [this](std::string_view line) {
        if (log_)
            log_(line);
    });
}

const std::set<std::u8string>& PackageWatch::oversized() const noexcept
{
    return snapshot_.oversized;
}

bool PackageWatch::caches_settled() const
{
    if (!state_ || state_->signal != WatchSignal::Quiet)
        return false;
    for (const auto& package : packages_) {
        const auto it = state_->caches.find(identity(package));
        if (it == state_->caches.end() || !it->second.valid)
            return false;
        if (PackageWatchState::cache_in_grace(it->second))
            return false;
    }
    return true;
}

void PackageWatch::reuse_cached(const PackageInfo& package, PackageRead& read) const
{
    read.key = identity(package);
    read.id = package.id;
    read.root = package.root;
    const auto it = state_->caches.find(read.key);
    if (it == state_->caches.end() || !it->second.valid)
        return;
    read.state = it->second.state;
    read.complete = it->second.complete;
    read.over_caps = it->second.over_caps;
    read.cap_error = it->second.cap_error;
    read.caps_evaluated = true;
}

bool PackageWatch::reread_cached(const PackageInfo& package, PackageRead& read)
{
    const auto key = identity(package);
    const auto it = state_->caches.find(key);
    if (it == state_->caches.end() || !it->second.valid)
        return false;
    auto& cache = it->second;
    if (!cache.complete)
        return false;

    struct Fresh {
        std::uintmax_t size = 0;
        std::filesystem::file_time_type mtime{};
        bool due = false;
    };
    std::vector<Fresh> fresh;
    fresh.reserve(cache.files.size());
    for (const auto& file : cache.files) {
        const auto meta = file_meta(package.root / utf8_path(file.relative));
        if (!meta.ok || meta.file_size != file.file_size)
            return false;
        Fresh row;
        row.size = meta.file_size;
        row.mtime = meta.mtime;
        row.due = meta.mtime != file.last_write_time || metadata_within_grace(meta.mtime);
        fresh.push_back(row);
    }

    read.key = key;
    read.id = package.id;
    read.root = package.root;
    read.state = cache.state;
    read.complete = true;
    read.over_caps = cache.over_caps;
    read.cap_error = cache.cap_error;
    read.caps_evaluated = true;
    for (std::size_t i = 0u; i < cache.files.size(); ++i) {
        if (!fresh[i].due)
            continue;
        std::string bytes;
        ++last_content_reads_;
        if (!read_regular_prefix(package.root / utf8_path(cache.files[i].relative), max_source_bytes_,
                                 bytes)) {
            continue;
        }
        cache.files[i].file_size = fresh[i].size;
        cache.files[i].last_write_time = fresh[i].mtime;
        if (cache.files[i].entry) {
            if (bytes.size() > max_source_bytes_) {
                read.state.item.reset();
                read.state.oversized = true;
            } else {
                if (!read.state.item) {
                    PackageScriptSource item;
                    item.package = package;
                    read.state.item = std::move(item);
                }
                read.state.item->package = package;
                read.state.item->source = std::move(bytes);
                read.state.oversized = false;
            }
        } else if (read.state.item && !cache.files[i].module_key.empty()) {
            read.state.item->modules.insert_or_assign(
                cache.files[i].module_key, module_version_hash(bytes, max_source_bytes_));
        }
    }
    cache.state = read.state;
    cache.over_caps = read.over_caps;
    cache.cap_error = read.cap_error;
    return true;
}

void PackageWatch::rescan_caps(const PackageInfo& package, PackageRead& read)
{
    reuse_cached(package, read);
    if (!read.state.item || !read.complete)
        return;
    ++last_tree_scans_;
    std::string cap_error;
    std::vector<std::pair<std::filesystem::path, std::filesystem::file_time_type>> dirs;
    const bool ok = vise::mod_package::package_within_caps(
        package.root, cap_error, &dirs, /*include_asset_dirs=*/false);
    read.caps_evaluated = true;
    read.over_caps = !ok;
    read.cap_error = ok ? std::string{} : std::move(cap_error);
    auto& cache = state_->caches[read.key];
    cache.over_caps = read.over_caps;
    cache.cap_error = read.cap_error;
    cache.state = read.state;
    PackageWatchState::store_dirs(cache, package.root, dirs);
}

void PackageWatch::scan_package(const PackageInfo& package, PackageRead& read)
{
    read.key = identity(package);
    read.id = package.id;
    read.root = package.root;

    PackageWatchState::PackageCache old;
    if (const auto it = state_->caches.find(read.key); it != state_->caches.end())
        old = it->second;
    PackageWatchState::PackageCache fresh;
    PackageWatchState::remember_dir(fresh, package.root, package.root);

    const auto reuse_bytes = [&](const std::string& relative, const FileMeta& meta,
                                 std::string& contents, bool& oversized) {
        const auto* stamp = PackageWatchState::find_stamp(old, relative);
        if (!meta.ok || stamp == nullptr || stamp->file_size != meta.file_size ||
            stamp->last_write_time != meta.mtime || metadata_within_grace(meta.mtime))
            return false;
        if (stamp->entry && old.state.oversized) {
            oversized = true;
            return true;
        }
        if (stamp->entry && old.state.item && !old.state.oversized) {
            contents = old.state.item->source;
            oversized = false;
            return true;
        }
        return false;
    };

    std::vector<std::string_view> entry_segments;
    std::filesystem::path entry_path;
    // Containment is the component walk. Canonicalizing both paths on every poll
    // is a synchronous directory walk on the script thread.
    const bool have_segments = split_relative_segments(package.entry, entry_segments);
    if (have_segments && entry_segments.size() > 1u) {
        std::filesystem::path cursor = package.root;
        for (std::size_t i = 0; i + 1u < entry_segments.size(); ++i) {
            cursor /= utf8_path(entry_segments[i]);
            if (!is_plain_directory(cursor))
                break;
            PackageWatchState::remember_dir(fresh, package.root, cursor);
        }
    }
    const bool entry_ok = have_segments &&
                          plain_contained_file(package.root, entry_segments, entry_path);
    if (entry_ok) {
        const FileMeta meta = file_meta(entry_path);
        std::string contents;
        bool oversized = false;
        bool got = reuse_bytes(package.entry, meta, contents, oversized);
        if (!got && meta.ok && meta.file_size > max_source_bytes_) {
            oversized = true;
            got = true;
        }
        if (!got) {
            ++last_content_reads_;
            got = read_regular_prefix(entry_path, max_source_bytes_, contents);
            oversized = got && contents.size() > max_source_bytes_;
        }
        if (got && meta.ok) {
            PackageWatchState::FileStamp stamp;
            stamp.relative = package.entry;
            stamp.entry = true;
            stamp.file_size = meta.file_size;
            stamp.last_write_time = meta.mtime;
            fresh.files.push_back(std::move(stamp));
        }
        if (got && oversized) {
            read.state.oversized = true;
        } else if (got) {
            PackageScriptSource item;
            item.package = package;
            item.source = std::move(contents);
            bool complete = true;
            const std::filesystem::path lib = package.root / "scripts" / "lib";
            if (is_plain_directory(lib)) {
                PackageWatchState::remember_dir(fresh, package.root, package.root / "scripts");
                PackageWatchState::remember_dir(fresh, package.root, lib);
                ++last_tree_scans_;
                std::error_code ec;
                std::filesystem::recursive_directory_iterator it(
                    lib, std::filesystem::directory_options::skip_permission_denied, ec),
                    end;
                std::size_t scanned = 0u;
                for (; !ec && it != end; it.increment(ec)) {
                    if (++scanned > vise::mod_package::max_package_scan_entries) {
                        complete = false;
                        break;
                    }
                    const auto status = it->symlink_status(ec);
                    if (ec) {
                        complete = false;
                        break;
                    }
                    if (status_is_reparse(status)) {
                        std::error_code follow_ec;
                        if (std::filesystem::is_directory(it->status(follow_ec)) && !follow_ec)
                            it.disable_recursion_pending();
                        continue;
                    }
                    if (std::filesystem::is_directory(status)) {
                        PackageWatchState::remember_dir(fresh, package.root, it->path());
                        continue;
                    }
                    if (!std::filesystem::is_regular_file(status) ||
                        lowercase_extension(it->path()) != ".luau")
                        continue;
                    const std::filesystem::path rel = it->path().lexically_relative(lib);
                    std::string module_key = path_text(rel);
                    const std::size_t dot = module_key.rfind('.');
                    if (dot != std::string::npos)
                        module_key.resize(dot);
                    std::replace(module_key.begin(), module_key.end(), '\\', '/');
                    const std::string relative = relative_of(package.root, it->path());

                    std::error_code size_ec;
                    std::error_code time_ec;
                    const auto file_size = it->file_size(size_ec);
                    const auto mtime = it->last_write_time(time_ec);
                    const bool have_meta = !size_ec && !time_ec;
                    const auto* stamp = have_meta ? PackageWatchState::find_stamp(old, relative) : nullptr;
                    std::optional<std::size_t> version;
                    bool reused = false;
                    if (stamp != nullptr && stamp->file_size == file_size &&
                        stamp->last_write_time == mtime && !metadata_within_grace(mtime) &&
                        old.state.item) {
                        const auto found = old.state.item->modules.find(module_key);
                        if (found != old.state.item->modules.end() && found->second.has_value()) {
                            version = found->second;
                            reused = true;
                        }
                    }
                    if (!reused) {
                        std::string module_source;
                        ++last_content_reads_;
                        if (!read_regular_prefix(it->path(), max_source_bytes_, module_source)) {
                            item.modules.insert_or_assign(module_key, std::nullopt);
                        } else {
                            version = module_version_hash(module_source, max_source_bytes_);
                            item.modules.insert_or_assign(module_key, version);
                        }
                    } else {
                        item.modules.insert_or_assign(module_key, version);
                    }
                    if (have_meta) {
                        PackageWatchState::FileStamp file;
                        file.relative = relative;
                        file.module_key = module_key;
                        file.file_size = file_size;
                        file.last_write_time = mtime;
                        fresh.files.push_back(std::move(file));
                    }
                }
                if (ec || !complete)
                    read.complete = false;
            }
            if (read.complete)
                read.state.item = std::move(item);
        }
    }

    fresh.state = read.state;
    fresh.complete = read.complete;
    if (read.complete && read.state.item) {
        ++last_tree_scans_;
        std::vector<std::pair<std::filesystem::path, std::filesystem::file_time_type>> dirs;
        const bool ok = vise::mod_package::package_within_caps(
            package.root, fresh.cap_error, &dirs, /*include_asset_dirs=*/false);
        fresh.over_caps = !ok;
        if (ok)
            fresh.cap_error.clear();
        read.over_caps = fresh.over_caps;
        read.cap_error = fresh.cap_error;
        PackageWatchState::store_dirs(fresh, package.root, dirs);
    }
    read.caps_evaluated = true;
    fresh.valid = true;
    state_->caches.insert_or_assign(read.key, std::move(fresh));
}

void PackageWatch::fill_package(const PackageInfo& package, PackageRead& read)
{
    read.key = identity(package);
    read.id = package.id;
    read.root = package.root;
    const auto it = state_->caches.find(read.key);
    const bool valid = it != state_->caches.end() && it->second.valid;

    enum class Plan { reuse, reread, caps, full };
    Plan plan = Plan::full;
    switch (state_->signal) {
    case WatchSignal::Quiet:
        if (valid)
            plan = PackageWatchState::cache_in_grace(it->second) ? Plan::reread : Plan::reuse;
        break;
    case WatchSignal::Dirty:
        if (valid) {
            bool any = false;
            bool structural = false;
            bool content = false;
            bool caps = false;
            for (const auto& notice : state_->notices) {
                if (!same_text(notice.package_id, package.id))
                    continue;
                if (is_asset_subsystem_relative(notice.relative))
                    continue;
                any = true;
#ifdef _WIN32
                const bool shape = notice.action != FILE_ACTION_MODIFIED;
#else
                const bool shape = true;
#endif
                if (shape) {
                    structural = true;
                    continue;
                }
                bool tracked_file = same_text(notice.relative, package.entry);
                bool tracked_dir = notice.relative.empty();
                if (!tracked_file || !tracked_dir) {
                    for (const auto& file : it->second.files) {
                        if (same_text(file.relative, notice.relative))
                            tracked_file = true;
                    }
                    for (const auto& dir : it->second.dirs) {
                        if (same_text(dir.relative, notice.relative))
                            tracked_dir = true;
                    }
                }
                if (tracked_file)
                    content = true;
                else if (tracked_dir)
                    structural = true;
                else
                    caps = true;
            }
            if (!any)
                plan = PackageWatchState::cache_in_grace(it->second) ? Plan::reread : Plan::reuse;
            else if (structural)
                plan = Plan::full;
            else if (content)
                plan = Plan::reread;
            else if (caps)
                plan = Plan::caps;
            else
                plan = Plan::reuse;
        }
        break;
    case WatchSignal::Overflow:
        plan = Plan::full;
        break;
    case WatchSignal::Absent:
        if (!valid || !it->second.complete)
            break;
        if (!it->second.state.item && !it->second.state.oversized) {
            std::vector<std::string_view> entry_segments;
            std::filesystem::path entry_path;
            if (split_relative_segments(package.entry, entry_segments) &&
                plain_contained_file(package.root, entry_segments, entry_path)) {
                break;
            }
        }
        plan = Plan::reuse;
        for (const auto& dir : it->second.dirs) {
            std::error_code ec;
            const auto path = dir.relative == "." ? package.root
                                                  : package.root / utf8_path(dir.relative);
            const auto mtime = std::filesystem::last_write_time(path, ec);
            if (ec || mtime != dir.mtime) {
                plan = Plan::full;
                break;
            }
        }
        if (plan == Plan::full)
            break;
        for (const auto& file : it->second.files) {
            const auto meta = file_meta(package.root / utf8_path(file.relative));
            if (!meta.ok || meta.file_size != file.file_size) {
                plan = Plan::full;
                break;
            }
            if (meta.mtime != file.last_write_time || metadata_within_grace(meta.mtime))
                plan = Plan::reread;
        }
        break;
    }

    if (plan == Plan::reuse) {
        reuse_cached(package, read);
        return;
    }
    if (plan == Plan::reread && reread_cached(package, read))
        return;
    if (plan == Plan::caps) {
        rescan_caps(package, read);
        return;
    }
    scan_package(package, read);
}

bool PackageWatch::read_packages(std::vector<PackageRead>& reads)
{
    last_content_reads_ = 0;
    last_tree_scans_ = 0;
    if (!state_)
        state_ = std::make_unique<PackageWatchState>();

    // A completion that arrives after consume() is not pending anymore. Writes
    // that land before the next poll would never be reported, so keep taking
    // completions until the watch is pending again (or a few passes have run).
    bool have_signal = false;
    for (int pass = 0; pass < 3; ++pass) {
        if (!have_signal) {
            state_->signal = state_->watch.consume(state_->notices);
            have_signal = true;
        }

        if (caches_settled()) {
            unavailable_ = false;
            reads.clear();
            reads.reserve(packages_.size());
            for (const auto& package : packages_) {
                PackageRead read;
                reuse_cached(package, read);
                reads.push_back(std::move(read));
            }
        } else {
            if (!state_->watch.armed()) {
                unavailable_ = true;
                if (!is_plain_directory(directory_)) {
                    state_->watch.close();
                    state_->caches.clear();
                    return false;
                }
                unavailable_ = false;
                state_->watch.arm(directory_);
            } else {
                unavailable_ = false;
            }

            reads.clear();
            reads.reserve(packages_.size());
            for (const PackageInfo& package : packages_) {
                PackageRead read;
                fill_package(package, read);
                reads.push_back(std::move(read));
            }
        }

        const WatchSignal late = state_->watch.consume(state_->notices);
        if (late == WatchSignal::Quiet || late == WatchSignal::Absent)
            break;
        state_->signal = late;
        have_signal = true;
        last_content_reads_ = 0;
        last_tree_scans_ = 0;
    }
    return true;
}

const PackageSnapshot* PackageWatch::poll(double seconds, bool include_unchanged)
{
    if (std::isfinite(seconds) && seconds > 0)
        until_poll_ -= seconds;
    if (until_poll_ > 0)
        return nullptr;
    until_poll_ = poll_seconds;

    std::vector<PackageRead> reads;
    if (!read_packages(reads)) {
        pending_states_.clear();
        pending_ = false;
        return nullptr;
    }

    std::set<std::u8string> cap_rejected;
    for (auto& read : reads) {
        if (!read.complete) {
            pending_states_.erase(read.key);
            if (incomplete_reported_.insert(read.key).second && log_) {
                log_("Luau package '" + read.id + "' scan incomplete (entry limit or read "
                     "error); keeping the last known version");
            }
            cap_rejected.insert(read.key);
            continue;
        }
        incomplete_reported_.erase(read.key);

        if (read.state.item.has_value() && !read.caps_evaluated) {
            std::string cap_error;
            if (!vise::mod_package::package_within_caps(read.root, cap_error, nullptr, false)) {
                read.over_caps = true;
                read.cap_error = std::move(cap_error);
            }
            read.caps_evaluated = true;
        }
        if (read.over_caps) {
            cap_rejected.insert(read.key);
            pending_states_.erase(read.key);
            const auto published_it = published_states_.find(read.key);
            const bool has_published_item =
                published_it != published_states_.end() && published_it->second.item.has_value();
            const auto logged = cap_reported_.find(read.key);
            if (logged == cap_reported_.end() || logged->second != read.cap_error) {
                if (log_) {
                    log_("Luau package '" + read.id + "' " +
                         (has_published_item ? "not reloaded: " : "not loaded: ") + read.cap_error +
                         (has_published_item ? "; its last working version keeps running"
                                             : "; package contents stay unloaded"));
                }
                cap_reported_.insert_or_assign(read.key, read.cap_error);
            }
            continue;
        }
        cap_reported_.erase(read.key);

        PackageState published_state;
        if (const auto published_it = published_states_.find(read.key);
            published_it != published_states_.end()) {
            published_state = published_it->second;
        }
        if (read.state == published_state) {
            pending_states_.erase(read.key);
            continue;
        }
        const auto pending_it = pending_states_.find(read.key);
        if (pending_it == pending_states_.end() || !(pending_it->second == read.state)) {
            pending_states_.insert_or_assign(read.key, read.state);
            continue;
        }
        pending_states_.erase(pending_it);
        published_states_.insert_or_assign(read.key, std::move(read.state));
        pending_ = true;
    }

    PackageSnapshot snapshot;
    snapshot.cap_rejected = std::move(cap_rejected);
    for (const auto& package : packages_) {
        const auto key = identity(package);
        const auto found = published_states_.find(key);
        if (found == published_states_.end())
            continue;
        if (found->second.item)
            snapshot.scripts.push_back(*found->second.item);
        else if (found->second.oversized)
            snapshot.oversized.insert(key);
    }
    snapshot_ = std::move(snapshot);

    if (!std::exchange(pending_, false) && !include_unchanged)
        return nullptr;
    return &snapshot_;
}

} // namespace vise::luau
