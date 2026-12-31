#pragma once

#include "luau_config.hpp"

#include <chrono>
#include <cstddef>
#include <cstdint>
#include <filesystem>
#include <map>
#include <optional>
#include <set>
#include <string>
#include <vector>

namespace vise::luau {

// A same-size edit can share one filesystem timestamp. Callers re-read until the
// stamp is more than two seconds behind the file clock. Compare on that clock:
// MSVC and libstdc++ file clocks do not share a system_clock epoch.
inline bool metadata_within_grace(std::filesystem::file_time_type mtime) noexcept
{
    using clock = std::filesystem::file_time_type::clock;
    const auto now = clock::now();
    if (mtime >= now)
        return true;
    const auto grace = std::chrono::duration_cast<clock::duration>(std::chrono::seconds(2));
    if (now < std::filesystem::file_time_type::min() + grace)
        return true;
    return mtime >= (now - grace);
}

// The key a flat `<id>.luau` and `packages/<id>/` share: case-folded on Windows
// so a capitalization-only rename still counts as the same script.
inline std::u8string flat_shadow_key(std::u8string_view name)
{
#ifdef _WIN32
    std::u8string folded(name);
    for (char8_t& ch : folded) {
        if (ch >= u8'A' && ch <= u8'Z')
            ch = static_cast<char8_t>(ch - u8'A' + u8'a');
    }
    return folded;
#else
    return std::u8string(name);
#endif
}

class DirectoryWatch {
public:
    using Sources = std::map<std::u8string, std::string>;
    using Names = std::set<std::u8string>;
    // Why the last poll() could not use the folder.
    enum class Unavailable { no, unreadable, too_many_scripts, too_many_entries };

    explicit DirectoryWatch(std::filesystem::path directory,
                            std::size_t max_scripts = default_max_scripts,
                            std::size_t max_source_bytes = default_max_source_bytes);
    ~DirectoryWatch() noexcept;
    DirectoryWatch(const DirectoryWatch&) = delete;
    DirectoryWatch& operator=(const DirectoryWatch&) = delete;
    DirectoryWatch(DirectoryWatch&& other) noexcept;
    DirectoryWatch& operator=(DirectoryWatch&& other) noexcept;

    const std::filesystem::path& directory() const noexcept { return directory_; }
    std::size_t max_scripts() const noexcept { return max_scripts_; }
    std::size_t max_source_bytes() const noexcept { return max_source_bytes_; }
    // Module consumers also need stable polls when no entry script changed.
    // force_reload reads every file even when size and mtime match the cache.
    const Sources* poll(double seconds, bool include_unchanged = false, bool force_reload = false);
    // Opens performed by the poll that just ran. Zero when every settled file was reused.
    std::size_t last_content_reads() const noexcept { return last_content_reads_; }
    // The `.luau` files of the snapshot poll() last returned that are over max_source_bytes.
    // They are not in its Sources; a change to this set alone also makes a new snapshot.
    const Names& oversized() const noexcept;
    void accept() noexcept { pending_ = false; }
    bool unavailable() const noexcept { return unavailable_ != Unavailable::no; }
    Unavailable unavailable_reason() const noexcept { return unavailable_; }
    // The loadable `.luau` files the last poll() found when it reported too_many_scripts.
    std::size_t scripts_found() const noexcept { return scripts_found_; }
    // Directory entries (of any kind) scanned before the folder counts as too_many_entries.
    std::size_t entry_limit() const noexcept;
    // Flat names a package shadows: they are neither read nor counted against
    // max_scripts, so a package copy never costs a second slot.
    void set_shadowed_names(std::set<std::u8string> names)
    {
        if (shadowed_ != names) {
            shadowed_ = std::move(names);
            shadowed_dirty_ = true;
        }
    }

private:
    struct Snapshot {
        Sources sources;
        Names oversized;

        bool operator==(const Snapshot&) const = default;
    };

    struct CachedFile {
        std::uintmax_t file_size = 0;
        std::filesystem::file_time_type last_write_time{};
        std::string content;
        bool oversized = false;
        std::uint64_t seen_gen = 0;
    };

    enum class ScanOutcome { failed, unchanged, changed };

    ScanOutcome scan_directory(bool force_reload);
    void rebuild_observed_from_cache();
    void close_change_handle() noexcept;
    bool try_skip_unchanged_scan() noexcept;
    void ensure_change_handle_before_scan() noexcept;

    std::filesystem::path directory_;
    std::size_t max_scripts_ = default_max_scripts;
    std::size_t max_source_bytes_ = default_max_source_bytes;
    std::optional<Snapshot> observed_;
    std::map<std::u8string, CachedFile> cache_;
    std::set<std::u8string> shadowed_;
    std::vector<char> read_buffer_;
    double until_poll_ = 0;
    bool pending_ = false;
    bool shadowed_dirty_ = false;
    bool has_grace_files_ = true;
    std::uint64_t scan_gen_ = 0;
    void* change_handle_ = nullptr; // Win32 FindFirstChangeNotificationW handle (nullptr when unused)
    Unavailable unavailable_ = Unavailable::no;
    std::size_t scripts_found_ = 0;
    std::size_t last_content_reads_ = 0;
};

} // namespace vise::luau
