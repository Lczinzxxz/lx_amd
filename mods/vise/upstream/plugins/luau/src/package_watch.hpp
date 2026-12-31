#pragma once

#include "luau_config.hpp"

#include <cstddef>
#include <cstdint>
#include <filesystem>
#include <functional>
#include <map>
#include <memory>
#include <optional>
#include <set>
#include <string>
#include <string_view>
#include <vector>

namespace vise::luau {

// A one-folder package is `packages/<id>/` with a `vise.mod.json` manifest:
//
//   packages/<id>/vise.mod.json
//   packages/<id>/scripts/main.luau        (the declared entry, one per package)
//   packages/<id>/scripts/lib/*.luau       (modules, not separate scripts)
//   packages/<id>/assets/*                 (served through "@/assets/...")
//
// `packages/.disabled/<id>/` is never discovered. Manifest parsing and package
// discovery come from the shared `vise::mod_package` contract in
// <vise/mod_package.hpp>; the adapters below map its scan entries into
// `PackageInfo` and re-use its per-package file/byte caps for hot changes.

struct PackageInfo {
    std::string id;
    std::string name;
    std::string version;
    std::string entry; // normalized, relative to the package root ("scripts/main.luau")
    int load_order = 0;
    std::filesystem::path root;

    bool operator==(const PackageInfo&) const = default;
};

// Validates one package through `vise::mod_package::load_package_manifest` and maps
// it into `PackageInfo`. `error` receives the shared validation reason or the
// Luau-only per-package file/byte cap failure.
std::optional<PackageInfo> load_package_manifest(const std::filesystem::path& package_root,
                                                 std::string& error);

// Scans immediate `<packages_dir>/*/vise.mod.json` directories through
// `vise::mod_package::scan_packages`, skipping `packages/.disabled`, dot directories,
// symlinks, and valid packages without a Luau `entry` (asset-only / native-only).
// Every invalid active package produces exactly one `log` line; the rest still load.
// The result is sorted by `(load_order, id)`.
std::vector<PackageInfo> discover_packages(
    const std::filesystem::path& packages_dir,
    const std::function<void(std::string_view)>& log = {});

// Resolves an asset path after `@/` inside the package root. The first component must
// be `assets` (for example "assets/icon.png"). Rejects absolute/rooted paths, NUL, `..`,
// empty segments, Windows drive/UNC prefixes, symlinks/reparse points along the path and
// any other top-level directory. The file must be a regular file.
std::optional<std::filesystem::path> resolve_package_asset(
    const PackageInfo& package, std::string_view relative_path) noexcept;

// One loaded package entry: its manifest, entry source, and a version for every
// `scripts/lib/**/*.luau` module. Any module edit changes the snapshot, so the whole
// package reloads (not only the modules a script happened to require).
struct PackageScriptSource {
    PackageInfo package;
    std::string source;
    ModuleVersions modules;

    bool operator==(const PackageScriptSource&) const = default;
};

struct PackageSnapshot {
    std::vector<PackageScriptSource> scripts;
    // Entry identities (`<id>/<entry>`) whose entry file is over max_source_bytes.
    std::set<std::u8string> oversized;
    // Entry identities whose current files fail the shared caps or whose module
    // tree could not be scanned completely. The runtime keeps the last working VM
    // and defers reloading the package until this clears.
    std::set<std::u8string> cap_rejected;

    bool operator==(const PackageSnapshot&) const = default;
};

// Polls package entries exactly like DirectoryWatch polls flat scripts: a stable
// snapshot must match on two consecutive reads 250 ms apart, and only the entry plus
// `scripts/lib/**/*.luau` are read. Assets are never opened. A settled package is
// not opened or walked again until its files or directories change.
class PackageWatch {
public:
    using Log = std::function<void(std::string_view)>;

    PackageWatch(std::filesystem::path packages_dir, std::size_t max_source_bytes,
                 Log log = {});
    ~PackageWatch();
    PackageWatch(PackageWatch&&) noexcept;
    PackageWatch& operator=(PackageWatch&&) noexcept;
    PackageWatch(const PackageWatch&) = delete;
    PackageWatch& operator=(const PackageWatch&) = delete;

    const std::filesystem::path& directory() const noexcept { return directory_; }
    const std::vector<PackageInfo>& packages() const noexcept { return packages_; }
    std::size_t max_source_bytes() const noexcept { return max_source_bytes_; }

    const PackageSnapshot* poll(double seconds, bool include_unchanged = false);
    // Opens performed by the poll that just ran. Zero when every settled file was reused.
    std::size_t last_content_reads() const noexcept { return last_content_reads_; }
    // Recursive package walks (module tree or the shared file/byte cap) performed
    // by the poll that just ran. Zero when the previous walk is still current.
    std::size_t last_tree_scans() const noexcept { return last_tree_scans_; }
    const std::set<std::u8string>& oversized() const noexcept;
    void accept() noexcept { pending_ = false; }
    bool unavailable() const noexcept { return unavailable_; }

    // The identity of one package entry: `<id>/<entry>`.
    static std::u8string identity(const PackageInfo& package);

private:
    // One package's published/pending state: a live entry under the source
    // limit, an oversized entry, or absent (both empty).
    struct PackageState {
        std::optional<PackageScriptSource> item;
        bool oversized = false;

        bool operator==(const PackageState&) const = default;
    };

    struct PackageRead {
        std::u8string key;
        std::string id;
        std::filesystem::path root;
        PackageState state;
        bool complete = true;
        bool over_caps = false;
        bool caps_evaluated = false;
        std::string cap_error;
    };

    struct PackageWatchState;

    bool read_packages(std::vector<PackageRead>& reads);
    bool caches_settled() const;
    void reuse_cached(const PackageInfo& package, PackageRead& read) const;
    bool reread_cached(const PackageInfo& package, PackageRead& read);
    void rescan_caps(const PackageInfo& package, PackageRead& read);
    void scan_package(const PackageInfo& package, PackageRead& read);
    void fill_package(const PackageInfo& package, PackageRead& read);

    std::filesystem::path directory_;
    std::size_t max_source_bytes_ = default_max_source_bytes;
    Log log_;
    std::vector<PackageInfo> packages_;
    // Confirmed per-package states and the candidate awaiting a second matching read.
    std::map<std::u8string, PackageState> published_states_;
    std::map<std::u8string, PackageState> pending_states_;
    // Over-cap error already logged per package, and incomplete-scan warnings already logged.
    std::map<std::u8string, std::string> cap_reported_;
    std::set<std::u8string> incomplete_reported_;
    PackageSnapshot snapshot_;
    std::unique_ptr<PackageWatchState> state_;
    std::size_t last_content_reads_ = 0;
    std::size_t last_tree_scans_ = 0;
    double until_poll_ = 0;
    bool pending_ = false;
    bool unavailable_ = false;
};

} // namespace vise::luau
