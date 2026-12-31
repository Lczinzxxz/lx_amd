#pragma once

#include "stream_index.hpp"
#include "stream_needs.hpp"
#include "streaming_pools.hpp"

#include <cstdint>
#include <filesystem>
#include <fstream>
#include <sstream>
#include <string>
#include <unordered_set>
#include <vector>

namespace vise_vfs {

enum class StreamHookInstallResult : uint8_t {
    Installed = 0,
    AlreadyInstalled = 1,
    GameImageNotFound = 2,
    RawStreamerNotReady = 3,
    PrologueMismatch = 4,
    TrampolineAllocFailed = 5,
    ProtectFailed = 6,
    UnsupportedPlatform = 7,
    PatchBusy = 8,
};

[[nodiscard]] const char* stream_hook_result_name(StreamHookInstallResult r) noexcept;

// Private state-2 experiment, no public ABI change.
bool register_startup_fragments_1021(uintptr_t image, void* provider) noexcept;

// Vehicle Forge startup manifest: one "name hex" row per fragment.
// A complete add-on is stem.zft, stem_hi.zft, stem_mid.zft, stem_vehicleinfostr.zmt,
// and an optional stem_handlinginfo.zmt. Anything else is rejected.
enum class StartupManifestStatus : uint8_t {
    Ok = 0,
    Missing,
    Empty,
    Malformed,
};

struct StartupFragmentSpec {
    std::string name;
    std::string vfs_path;
    uint64_t expected = 0;
    uint32_t type = 0;
};

struct StartupManifest {
    StartupManifestStatus status = StartupManifestStatus::Missing;
    std::vector<StartupFragmentSpec> files;
};

[[nodiscard]] inline StartupManifest parse_startup_resource_manifest(std::istream& input) {
    StartupManifest out;
    if (!input) {
        out.status = StartupManifestStatus::Missing;
        return out;
    }
    std::unordered_set<std::string> seen;
    std::string line;
    while (std::getline(input, line)) {
        if (!line.empty() && line.back() == '\r') line.pop_back();
        std::istringstream row(line);
        std::string name;
        std::string hex;
        std::string extra;
        if (!(row >> name >> hex) || (row >> extra) || name.size() > 80u ||
            name.find_first_not_of("abcdefghijklmnopqrstuvwxyz0123456789_.") != std::string::npos ||
            name.size() < 4u || name.find('.') != name.size() - 4u || !seen.insert(name).second ||
            hex.find_first_not_of("0123456789abcdef") != std::string::npos) {
            out.status = StartupManifestStatus::Malformed;
            out.files.clear();
            return out;
        }
        const bool meta = name.ends_with("_vehicleinfostr.zmt") || name.ends_with("_handlinginfo.zmt");
        if ((!meta && !name.ends_with(".zft")) || hex.size() != (meta ? 8u : 16u)) {
            out.status = StartupManifestStatus::Malformed;
            out.files.clear();
            return out;
        }
        try {
            StartupFragmentSpec spec;
            spec.name = name;
            spec.vfs_path = "common:/sdk_addons/" + name;
            spec.expected = std::stoull(hex, nullptr, 16);
            spec.type = meta ? 11u : 3u;
            out.files.push_back(std::move(spec));
        } catch (...) {
            out.status = StartupManifestStatus::Malformed;
            out.files.clear();
            return out;
        }
    }
    if (!input.eof()) {
        out.status = StartupManifestStatus::Missing;
        out.files.clear();
        return out;
    }
    if (out.files.empty()) {
        out.status = StartupManifestStatus::Empty;
        return out;
    }
    std::size_t accounted = 0u;
    for (const auto& member : seen) {
        constexpr std::string_view suffix = "_vehicleinfostr.zmt";
        if (!member.ends_with(suffix)) continue;
        const auto stem = member.substr(0, member.size() - suffix.size());
        if (!seen.contains(stem + ".zft") || !seen.contains(stem + "_hi.zft") ||
            !seen.contains(stem + "_mid.zft")) {
            out.status = StartupManifestStatus::Malformed;
            out.files.clear();
            return out;
        }
        accounted += 4u + (seen.contains(stem + "_handlinginfo.zmt") ? 1u : 0u);
    }
    if (accounted != out.files.size()) {
        out.status = StartupManifestStatus::Malformed;
        out.files.clear();
        return out;
    }
    out.status = StartupManifestStatus::Ok;
    return out;
}

[[nodiscard]] inline StartupManifest load_startup_resource_manifest(const std::filesystem::path& path) {
    std::ifstream input(path);
    if (!input) {
        StartupManifest missing;
        missing.status = StartupManifestStatus::Missing;
        return missing;
    }
    return parse_startup_resource_manifest(input);
}

// Read-only snapshot of standard rows in the 1.0.2.1 `g_StreamingModuleTable`
// (RVA 0x0764AA10, 255 pointers). Empty when that image is not mapped.
[[nodiscard]] std::vector<StreamingPoolEntry> snapshot_streaming_pools_1021(uintptr_t base) noexcept;

// Runtime inline hook on VI 1.0.2.1 `strPackfileManager::RegisterStreamingFile`
// (RVA 0x0258E220, exact 16-byte position-independent prologue) paired with
// `RawStreamer::sm_Instance` (RVA 0x07BC7FC0, collection 0).
//
// Enables FiveM `stream/`-style single-file overrides and brand-new add-on
// streaming asset registration from `mods/stream/` without copying `.rpf` archives.
class StreamHook {
public:
    StreamHook() = default;
    ~StreamHook() noexcept;

    StreamHook(const StreamHook&) = delete;
    StreamHook& operator=(const StreamHook&) = delete;

    // At the resolved 1.0.2.1 base, verifies RawStreamer::sm_Instance vtable
    // and the 16-byte RegisterStreamingFile prologue, then installs the hook.
    // File binding is deferred to the mount or title thread.
    [[nodiscard]] StreamHookInstallResult install(uintptr_t base,
                                                  StreamIndex* index,
                                                  StreamLogFn log_fn = nullptr,
                                                  void* log_user = nullptr,
                                                  std::string* out_detail = nullptr) noexcept;

    // Must be called on the game main/title thread (e.g. from VISE tick).
    // Binds any newly scanned Pending entries to RawStreamer, registers brand-new
    // add-on assets, safely rebinds unloaded existing slots, and skips already-loaded
    // assets without risking the 0x0258E3B2 int3 assertion.
    StreamSyncSummary sync_pending_on_main_thread() noexcept;

    // Title thread only. Holds or lets go of the textures in `.needs` lists for the
    // stream files whose slots are loaded (stream_needs.hpp). Lines for vise.log are
    // appended to `log`. Does nothing on another build, or after a texture-set call faulted.
    void update_needed_textures(NeedsResidency& needs, std::vector<std::string>& log) noexcept;

    // Title thread. Takes the `.needs` lists of a scan: a list as before keeps its sets,
    // the others are let go (NeedsResidency::replace).
    void replace_needed_textures(NeedsResidency& needs, std::vector<NeedsList> lists,
                                 std::vector<std::string>& log) noexcept;

    // Title thread or shutdown. Lets go of every texture set `needs` holds.
    void release_needed_textures(NeedsResidency& needs, std::vector<std::string>& log) noexcept;

    // Called during startup, before publishing the runtime to other threads.
    void register_addons_at_next_mount() noexcept { early_addons_requested_ = true; }

    // A false result means the runtime must stay alive because hook retirement
    // or the bounded drain could not complete.
    [[nodiscard]] bool uninstall() noexcept;

    [[nodiscard]] bool installed() const noexcept;
private:
    bool early_addons_requested_ = false;
};

} // namespace vise_vfs
