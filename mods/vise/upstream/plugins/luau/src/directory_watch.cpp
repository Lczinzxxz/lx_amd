#include "directory_watch.hpp"

#include <algorithm>
#include <cmath>
#include <fstream>
#include <system_error>
#include <utility>

#if defined(_WIN32)
#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#ifndef NOMINMAX
#define NOMINMAX
#endif
#include <windows.h>
#else
#include <cerrno>
#include <fcntl.h>
#include <sys/stat.h>
#include <unistd.h>
#endif

namespace vise::luau {

namespace {
constexpr double poll_seconds = 0.25;
constexpr std::size_t min_directory_limit = 64;

std::filesystem::path normalize_watch_directory(std::filesystem::path dir)
{
    if (dir.empty())
        return dir;
    dir = dir.lexically_normal();
    while (!dir.has_filename() && dir.has_relative_path()) {
        std::filesystem::path parent = dir.parent_path();
        if (parent == dir)
            break;
        dir = std::move(parent);
    }
    return dir;
}
}

DirectoryWatch::DirectoryWatch(std::filesystem::path directory, std::size_t max_scripts,
                               std::size_t max_source_bytes)
    : directory_(normalize_watch_directory(std::move(directory))),
      max_scripts_(std::clamp(max_scripts, min_max_scripts, upper_max_scripts)),
      max_source_bytes_(
          std::clamp(max_source_bytes, min_max_source_bytes, upper_max_source_bytes))
{
}

DirectoryWatch::~DirectoryWatch() noexcept
{
    close_change_handle();
}

DirectoryWatch::DirectoryWatch(DirectoryWatch&& other) noexcept
    : directory_(std::move(other.directory_)),
      max_scripts_(other.max_scripts_),
      max_source_bytes_(other.max_source_bytes_),
      observed_(std::move(other.observed_)),
      cache_(std::move(other.cache_)),
      shadowed_(std::move(other.shadowed_)),
      read_buffer_(std::move(other.read_buffer_)),
      until_poll_(other.until_poll_),
      pending_(other.pending_),
      shadowed_dirty_(other.shadowed_dirty_),
      has_grace_files_(other.has_grace_files_),
      scan_gen_(other.scan_gen_),
      change_handle_(std::exchange(other.change_handle_, nullptr)),
      unavailable_(other.unavailable_),
      scripts_found_(other.scripts_found_),
      last_content_reads_(other.last_content_reads_)
{
}

DirectoryWatch& DirectoryWatch::operator=(DirectoryWatch&& other) noexcept
{
    if (this == &other)
        return *this;
    close_change_handle();
    directory_ = std::move(other.directory_);
    max_scripts_ = other.max_scripts_;
    max_source_bytes_ = other.max_source_bytes_;
    observed_ = std::move(other.observed_);
    cache_ = std::move(other.cache_);
    shadowed_ = std::move(other.shadowed_);
    read_buffer_ = std::move(other.read_buffer_);
    until_poll_ = other.until_poll_;
    pending_ = other.pending_;
    shadowed_dirty_ = other.shadowed_dirty_;
    has_grace_files_ = other.has_grace_files_;
    scan_gen_ = other.scan_gen_;
    change_handle_ = std::exchange(other.change_handle_, nullptr);
    unavailable_ = other.unavailable_;
    scripts_found_ = other.scripts_found_;
    last_content_reads_ = other.last_content_reads_;
    return *this;
}

void DirectoryWatch::close_change_handle() noexcept
{
#if defined(_WIN32)
    if (change_handle_ != nullptr && change_handle_ != INVALID_HANDLE_VALUE)
        ::FindCloseChangeNotification(static_cast<HANDLE>(change_handle_));
    change_handle_ = nullptr;
#endif
}

void DirectoryWatch::ensure_change_handle_before_scan() noexcept
{
#if defined(_WIN32)
    if (change_handle_ != nullptr || directory_.empty())
        return;
    const DWORD attrs = ::GetFileAttributesW(directory_.c_str());
    if (attrs == INVALID_FILE_ATTRIBUTES || (attrs & FILE_ATTRIBUTE_DIRECTORY) == 0u ||
        (attrs & FILE_ATTRIBUTE_REPARSE_POINT) != 0u) {
        return;
    }
    constexpr DWORD kFilter = FILE_NOTIFY_CHANGE_FILE_NAME | FILE_NOTIFY_CHANGE_DIR_NAME |
                              FILE_NOTIFY_CHANGE_ATTRIBUTES | FILE_NOTIFY_CHANGE_SIZE |
                              FILE_NOTIFY_CHANGE_LAST_WRITE;
    HANDLE h = ::FindFirstChangeNotificationW(directory_.c_str(), FALSE, kFilter);
    if (h != nullptr && h != INVALID_HANDLE_VALUE)
        change_handle_ = static_cast<void*>(h);
#endif
}

bool DirectoryWatch::try_skip_unchanged_scan() noexcept
{
#if defined(_WIN32)
    if (change_handle_ == nullptr || change_handle_ == INVALID_HANDLE_VALUE)
        return false;
    if (has_grace_files_ || shadowed_dirty_ || pending_ || !observed_.has_value() ||
        unavailable_ != Unavailable::no) {
        return false;
    }
    const DWORD status = ::WaitForSingleObject(static_cast<HANDLE>(change_handle_), 0u);
    if (status == WAIT_TIMEOUT) {
        last_content_reads_ = 0u;
        return true;
    }
    if (status == WAIT_OBJECT_0) {
        // Re-arm before scanning so any edit during the scan is captured on the next poll.
        for (int i = 0; i < 8; ++i) {
            if (!::FindNextChangeNotification(static_cast<HANDLE>(change_handle_))) {
                close_change_handle();
                break;
            }
            if (::WaitForSingleObject(static_cast<HANDLE>(change_handle_), 0u) != WAIT_OBJECT_0)
                break;
        }
        return false;
    }
    close_change_handle();
    return false;
#else
    return false;
#endif
}

const DirectoryWatch::Names& DirectoryWatch::oversized() const noexcept
{
    static const Names none;
    return observed_ ? observed_->oversized : none;
}

std::size_t DirectoryWatch::entry_limit() const noexcept
{
    return std::max(min_directory_limit, max_scripts_ * 4u);
}

void DirectoryWatch::rebuild_observed_from_cache()
{
    Snapshot snapshot;
    for (const auto& [name, entry] : cache_) {
        if (entry.oversized)
            snapshot.oversized.insert(name);
        else
            snapshot.sources.emplace(name, entry.content);
    }
    observed_ = std::move(snapshot);
}

DirectoryWatch::ScanOutcome DirectoryWatch::scan_directory(bool force_reload)
{
    last_content_reads_ = 0;
    unavailable_ = Unavailable::unreadable;
    std::error_code error;
    // The configured scripts folder may itself be a link to a shared one.
    if (!std::filesystem::is_directory(directory_, error) || error) {
        close_change_handle();
        return ScanOutcome::failed;
    }

    // Open the change notification handle before enumerating so changes arriving
    // during or right after this scan are never missed on subsequent polls.
    ensure_change_handle_before_scan();

    std::filesystem::directory_iterator it(directory_, error), end;
    if (error) {
        close_change_handle();
        return ScanOutcome::failed;
    }

    const std::uint64_t gen = ++scan_gen_;
    std::size_t scanned = 0;
    std::size_t loadable = 0;
    std::size_t seen_cached = 0;
    bool any_in_grace = false;
    bool any_change = !observed_.has_value() || shadowed_dirty_;
    const std::size_t directory_limit = entry_limit();
    auto& contents = read_buffer_;

    struct PendingCacheWrite {
        std::u8string name;
        CachedFile entry;
    };
    struct PendingMetaUpdate {
        std::map<std::u8string, CachedFile>::iterator it;
        std::uintmax_t file_size = 0;
        std::filesystem::file_time_type last_write_time{};
    };
    struct UncachedEntry {
        std::u8string name;
        std::string content;
        bool oversized = false;
    };

    // Staged until the scan finishes so a mid-loop failure never mutates cache_.
    std::vector<PendingCacheWrite> pending_writes;
    std::vector<PendingMetaUpdate> pending_meta;
    std::vector<UncachedEntry> uncached_entries;

    for (; !error && it != end; it.increment(error)) {
        if (++scanned > directory_limit) {
            unavailable_ = Unavailable::too_many_entries;
            close_change_handle();
            return ScanOutcome::failed;
        }
        const auto& path = it->path();
        if (path.extension() != ".luau")
            continue;
        const std::u8string name = path.filename().u8string();
        // A package owns this name: the flat copy neither loads nor takes a slot.
        if (shadowed_.contains(flat_shadow_key(name)))
            continue;

        const auto status = it->symlink_status(error);
        if (error) {
            close_change_handle();
            return ScanOutcome::failed;
        }
        if (!std::filesystem::is_regular_file(status))
            continue;
        std::error_code size_ec;
        std::error_code time_ec;
        // directory_entry already has both from FindNextFileW / the cached stat.
        const auto file_size = it->file_size(size_ec);
        const auto mtime = it->last_write_time(time_ec);
        const bool have_meta = !size_ec && !time_ec;
        const bool in_grace = !have_meta || metadata_within_grace(mtime);
        if (in_grace)
            any_in_grace = true;

        const auto cached = cache_.find(name);
        if (have_meta && !force_reload && cached != cache_.end() &&
            cached->second.file_size == file_size && cached->second.last_write_time == mtime &&
            !in_grace) {
            if (cached->second.seen_gen != gen) {
                cached->second.seen_gen = gen;
                ++seen_cached;
            }
            if (!cached->second.oversized)
                ++loadable;
            continue;
        }

        // Reuse the bounded buffer across polls. Empty folders never need it.
        if (contents.empty())
            contents.resize(max_source_bytes_ + 1u);
        ++last_content_reads_;

        bool oversized = false;
        std::string bytes;
#if !defined(_WIN32)
        const int fd = ::open(path.c_str(), O_RDONLY | O_NOFOLLOW | O_NONBLOCK | O_CLOEXEC);
        if (fd < 0) {
            if (errno == ELOOP)
                continue;
            return ScanOutcome::failed;
        }
        struct stat st{};
        if (::fstat(fd, &st) != 0) {
            ::close(fd);
            return ScanOutcome::failed;
        }
        if (!S_ISREG(st.st_mode)) {
            ::close(fd);
            continue;
        }
        std::size_t total_read = 0u;
        bool read_ok = true;
        while (total_read < contents.size()) {
            const ssize_t n =
                ::read(fd, contents.data() + total_read, contents.size() - total_read);
            if (n > 0) {
                total_read += static_cast<std::size_t>(n);
            } else if (n == 0) {
                break;
            } else if (errno == EINTR) {
                continue;
            } else {
                read_ok = false;
                break;
            }
        }
        ::close(fd);
        if (!read_ok)
            return ScanOutcome::failed;
        if (total_read > max_source_bytes_)
            oversized = true;
        else
            bytes.assign(contents.data(), total_read);
#else
        std::ifstream file(path, std::ios::binary);
        if (!file.is_open()) {
            close_change_handle();
            return ScanOutcome::failed;
        }
        file.read(contents.data(), static_cast<std::streamsize>(contents.size()));
        if (file.bad()) {
            close_change_handle();
            return ScanOutcome::failed;
        }
        if (!file.eof() || file.gcount() > static_cast<std::streamsize>(max_source_bytes_)) {
            oversized = true;
        } else {
            bytes.assign(contents.data(), static_cast<std::size_t>(file.gcount()));
        }
#endif
        if (!oversized)
            ++loadable;

        if (have_meta) {
            if (cached != cache_.end()) {
                if (cached->second.seen_gen != gen) {
                    cached->second.seen_gen = gen;
                    ++seen_cached;
                }
                const bool same_payload = (cached->second.oversized == oversized) &&
                                          (oversized || cached->second.content == bytes);
                if (same_payload) {
                    pending_meta.push_back({cached, file_size, mtime});
                    continue;
                }
            }
            CachedFile fresh;
            fresh.file_size = file_size;
            fresh.last_write_time = mtime;
            fresh.oversized = oversized;
            fresh.seen_gen = gen;
            if (!oversized)
                fresh.content = std::move(bytes);
            pending_writes.push_back({name, std::move(fresh)});
            any_change = true;
            continue;
        }

        any_change = true;
        uncached_entries.push_back({name, std::move(bytes), oversized});
    }
    if (error) {
        close_change_handle();
        return ScanOutcome::failed;
    }

    if (seen_cached != cache_.size())
        any_change = true;

    // Commit cache updates now that the entire directory scan succeeded.
    for (const auto& meta : pending_meta) {
        meta.it->second.file_size = meta.file_size;
        meta.it->second.last_write_time = meta.last_write_time;
    }
    if (seen_cached != cache_.size()) {
        std::erase_if(cache_, [gen](const auto& item) { return item.second.seen_gen != gen; });
    }
    for (auto& write : pending_writes) {
        cache_.insert_or_assign(std::move(write.name), std::move(write.entry));
    }

    if (loadable > max_scripts_) {
        unavailable_ = Unavailable::too_many_scripts;
        scripts_found_ = loadable;
        close_change_handle();
        return ScanOutcome::failed;
    }

    unavailable_ = Unavailable::no;
    shadowed_dirty_ = false;
    has_grace_files_ = any_in_grace || !uncached_entries.empty();

    if (!any_change && observed_.has_value())
        return ScanOutcome::unchanged;

    Snapshot next;
    for (const auto& [name, entry] : cache_) {
        if (entry.oversized)
            next.oversized.insert(name);
        else
            next.sources.emplace(name, entry.content);
    }
    for (auto& entry : uncached_entries) {
        if (entry.oversized)
            next.oversized.insert(std::move(entry.name));
        else
            next.sources.emplace(std::move(entry.name), std::move(entry.content));
    }
    if (observed_ && *observed_ == next)
        return ScanOutcome::unchanged;
    observed_ = std::move(next);
    return ScanOutcome::changed;
}

const DirectoryWatch::Sources* DirectoryWatch::poll(double seconds, bool include_unchanged,
                                                   bool force_reload)
{
    if (std::isfinite(seconds) && seconds > 0)
        until_poll_ -= seconds;
    if (until_poll_ > 0)
        return nullptr;
    until_poll_ = poll_seconds;

    if (!force_reload && try_skip_unchanged_scan()) {
        return include_unchanged ? &observed_->sources : nullptr;
    }

    const ScanOutcome outcome = scan_directory(force_reload);
    if (outcome == ScanOutcome::failed) {
        observed_.reset();
        pending_ = false;
        return nullptr;
    }
    if (outcome == ScanOutcome::changed) {
        pending_ = true;
        return nullptr;
    }
    if (!std::exchange(pending_, false) && !include_unchanged)
        return nullptr;

    return &observed_->sources;
}

} // namespace vise::luau
