#pragma once

#include <vise/atomic_shared_ptr.hpp>

#include <algorithm>
#include <atomic>
#include <cctype>
#include <cmath>
#include <cstdint>
#include <cstdio>
#include <cstring>
#include <filesystem>
#include <fstream>
#include <limits>
#include <memory>
#include <mutex>
#include <shared_mutex>
#include <string>
#include <unordered_set>
#include <string_view>
#include <system_error>
#include <type_traits>
#include <unordered_map>
#include <utility>
#include <vector>

#if !defined(_WIN32) || defined(PENGVIN_NATIVE)
#include "vfs_platform.hpp" // PengVIn port
#endif

namespace vise_vfs {

// VI 1.0.2.1 local UTF-8 path cap (matches fiDeviceLocal::FixName 255-char buffer).
inline constexpr std::size_t kStreamMaxPathBytes = 250u;

// `<stream file>.needs`: the textures a loose stream file needs (stream_needs.hpp).
inline constexpr std::string_view kNeedsSidecarExt = "needs";

// Verified RAGE9 1.0.2.1 sentinel constants for RawStreamer / strPackfileManager.
inline constexpr uint16_t kInvalidRawEntryIndex = 0xFFFFu;
inline constexpr uint32_t kInvalidFileTypeId    = 0xFFu;
inline constexpr uint32_t kInvalidLocalSlot     = 0x3FFFFFu;
inline constexpr uint32_t kInvalidStrIndex      = 0xFFFFFFFFu;
inline constexpr uint32_t kGameInvalidStrIndex  = 0x0FFFFFFFu;
inline constexpr uint32_t kDrawableType           = 0x02u; // .zdr
inline constexpr uint32_t kFragmentType           = 0x03u; // .zft
inline constexpr uint32_t kDrawableDictionaryType = 0x04u; // .zdd

// Archive TOC column 0x97C27D974803FFEC: external textures the game keeps ready
// for these drawable-like resources. A loose file has no such list.
[[nodiscard]] inline constexpr bool has_stock_texture_list(uint32_t type_id) noexcept {
    return type_id == kDrawableType || type_id == kFragmentType ||
           type_id == kDrawableDictionaryType;
}
inline constexpr uint32_t kStaticBoundsFileTypeId = 0x06u;
inline constexpr uint32_t kMapDataFileTypeId    = 0x49u;
inline constexpr uint32_t kMapTypesFileTypeId   = 0x4Au;
inline constexpr uint32_t kRsc8Magic            = 0x38435352u; // "RSC8"
inline constexpr uint32_t kNetworkDefFileTypeId    = 0x40u; // .mrf NetworkDefStore, raw, version 0
inline constexpr uint32_t kClipDictFileTypeId      = 0x43u; // .zcd ClipStore, RSC8 version 65
inline constexpr uint32_t kFrameFilterFileTypeId   = 0x56u; // .zfd FrameFilterStore, RSC8 version 6
inline constexpr uint32_t kMotionMatcherFileTypeId = 0x66u; // .zmmd MotionMatcherStore, RSC8 version 36
inline constexpr uint32_t kMoveMagic               = 0x45566F4Du; // "MoVE"
inline constexpr uint32_t kMoveVersion19           = 19u;

#include "anim_stream_catalog.hpp"

[[nodiscard]] inline constexpr bool is_mount_only_stream_type(uint32_t type_id) noexcept {
    return type_id == kStaticBoundsFileTypeId || type_id == kMapDataFileTypeId;
}

[[nodiscard]] inline bool is_map_loose_ext(std::string_view ext) noexcept {
    return anim_detail::ext_is(ext, "zmap") || anim_detail::ext_is(ext, "zbn");
}

// StaticBoundsStore expects RSC8 version 0x2F. CMapData keeps its own version
// but always stores a nonzero name hash64 at system +0x10.
inline constexpr uint32_t kStaticBoundsResourceVersion = 0x2Fu;

struct MapLooseValidate {
    bool ok = false;
    const char* reason = "map stream rejected";
    uint32_t resource_version = 0u;
    uint64_t name_hash64 = 0u;
};

[[nodiscard]] inline MapLooseValidate validate_map_loose_file(std::string_view utf8_path,
                                                              std::string_view ext) {
    MapLooseValidate out{};
    if (!is_map_loose_ext(ext)) {
        out.ok = true;
        out.reason = nullptr;
        return out;
    }
    const bool bounds = anim_detail::ext_is(ext, "zbn");
    const char* small = bounds ? "zbn: file smaller than 16 bytes" : "zmap: file smaller than 16 bytes";
    const char* magic = bounds ? "zbn: missing RSC8 magic" : "zmap: missing RSC8 magic";
    const char* truncated = bounds ? "zbn: file truncated before RSC8 pages"
                                   : "zmap: file truncated before RSC8 pages";
    const std::filesystem::path path(
        std::u8string(reinterpret_cast<const char8_t*>(utf8_path.data()), utf8_path.size()));
    const auto file = anim_detail::read_file_prefix(path, 16u + 0x18u);
    if (!file.ok) {
        out.reason = file.reason != nullptr ? file.reason : small;
        return out;
    }
    if (file.bytes.size() < 16u || file.file_size < 16u) {
        out.reason = small;
        return out;
    }
    uint32_t mag = 0u;
    uint32_t ver = 0u;
    uint32_t sys_flags = 0u;
    uint32_t gfx_flags = 0u;
    if (!anim_detail::read_u32(file.bytes.data(), file.bytes.size(), 0u, mag) || mag != kRsc8Magic) {
        out.reason = magic;
        return out;
    }
    if (!anim_detail::read_u32(file.bytes.data(), file.bytes.size(), 4u, ver) ||
        !anim_detail::read_u32(file.bytes.data(), file.bytes.size(), 8u, sys_flags) ||
        !anim_detail::read_u32(file.bytes.data(), file.bytes.size(), 12u, gfx_flags)) {
        out.reason = small;
        return out;
    }
    const uint32_t version = anim_detail::rsc_nibble_version(sys_flags, gfx_flags);
    if (static_cast<uint8_t>(ver & 0xFFu) != static_cast<uint8_t>(version) || version == 0u) {
        out.reason = bounds ? "zbn: RSC8 version nibbles do not match the version byte"
                            : "zmap: RSC8 version nibbles do not match the version byte";
        return out;
    }
    if (bounds && version != kStaticBoundsResourceVersion) {
        out.reason = "zbn: RSC8 version is not 47";
        return out;
    }
    const uint32_t sys_size = sys_flags & 0x7FFFFFF0u;
    const uint32_t gfx_size = gfx_flags & 0xFFFFFFF0u;
    if (sys_size < 0x18u) {
        out.reason = bounds ? "zbn: system page smaller than 24 bytes" : "zmap: system page smaller than 24 bytes";
        return out;
    }
    if (!anim_detail::rsc_pages_fit(file.file_size, sys_size, gfx_size)) {
        out.reason = truncated;
        return out;
    }
    if (!bounds) {
        if (file.bytes.size() < 16u + 0x18u) {
            out.reason = truncated;
            return out;
        }
        uint64_t name_hash = 0u;
        if (!anim_detail::read_u64(file.bytes.data(), file.bytes.size(), 16u + 0x10u, name_hash) ||
            name_hash == 0u) {
            out.reason = "zmap: name hash64 at system +0x10 is zero";
            return out;
        }
        out.name_hash64 = name_hash;
    }
    out.ok = true;
    out.reason = nullptr;
    out.resource_version = version;
    return out;
}

// Header check plus the clip dictionary walk. A bad table is skipped before
// RawStreamer so ClipStore never places it.
[[nodiscard]] inline AnimValidateResult validate_zcd_clip_dictionary(std::string_view utf8_path) {
    std::vector<uint8_t> sys;
    const char* reason = nullptr;
    if (!load_zcd_system_image(utf8_path, sys, reason)) {
        return anim_detail::reject(reason != nullptr ? reason : "zcd: file is unreadable");
    }
    const auto parsed = parse_zcd_system_image(sys.data(), sys.size(), "clip", 0u);
    if (!parsed.ok) {
        return anim_detail::reject(parsed.reason != nullptr ? parsed.reason : "zcd: clip table rejected");
    }
    AnimValidateResult out{};
    out.ok = true;
    out.reason = nullptr;
    out.sys_size = static_cast<uint32_t>(sys.size());
    return out;
}

// Returns nullptr when the loose file may be handed to RawStreamer.
[[nodiscard]] inline const char* preflight_stream_file(std::string_view utf8_path,
                                                       std::string_view ext) {
    if (is_animation_loose_ext(ext)) {
        const AnimValidateResult pre = validate_animation_loose_file(utf8_path, ext);
        if (!pre.ok) {
            return pre.reason != nullptr ? pre.reason : "animation stream rejected";
        }
        if (anim_detail::ext_is(ext, "zcd")) {
            const AnimValidateResult deep = validate_zcd_clip_dictionary(utf8_path);
            if (!deep.ok) {
                return deep.reason != nullptr ? deep.reason : "zcd: clip table rejected";
            }
        }
        return nullptr;
    }
    if (is_map_loose_ext(ext)) {
        const MapLooseValidate pre = validate_map_loose_file(utf8_path, ext);
        if (!pre.ok) {
            return pre.reason != nullptr ? pre.reason : "map stream rejected";
        }
    }
    return nullptr;
}

[[nodiscard]] inline bool valid_stream_index(uint32_t index) noexcept {
    return index < kGameInvalidStrIndex;
}

enum class StreamEntryState : uint8_t {
    Pending = 0,
    BoundToRaw = 1,
    InterceptedAtMount = 2,
    RegisteredAddon = 3,
    ReplacedLate = 4,
    SkippedLoaded = 5,
    Failed = 6,
    RequestedMapTypes = 7,
};

[[nodiscard]] inline const char* stream_entry_state_name(StreamEntryState s) noexcept {
    switch (s) {
        case StreamEntryState::Pending:            return "pending";
        case StreamEntryState::BoundToRaw:         return "bound_to_raw";
        case StreamEntryState::InterceptedAtMount: return "intercepted_at_mount";
        case StreamEntryState::RegisteredAddon:    return "registered_addon";
        case StreamEntryState::ReplacedLate:       return "replaced_late";
        case StreamEntryState::SkippedLoaded:      return "skipped_loaded";
        case StreamEntryState::Failed:             return "failed";
        case StreamEntryState::RequestedMapTypes:  return "requested_map_types";
        default:                                   return "unknown";
    }
}

enum class StreamEventKind : uint8_t {
    Bound = 0,
    BindFailed = 1,
    InterceptedAtMount = 2,
    RegisteredAddon = 3,
    ReplacedLate = 4,
    SkippedLoaded = 5,
    SyncError = 6,
    RequestedMapTypes = 7,
};

inline constexpr char kAnimGraphRegisteredEvent[] = "vise.vfs.animgraph_registered";

// Mounted .mrf graphs are announced on RegisteredAddon and InterceptedAtMount.
// Late replacement keeps the generic anim_registered event only.
[[nodiscard]] inline bool should_emit_animgraph_registered(StreamEventKind kind,
                                                           uint32_t type_id,
                                                           std::string_view ext) noexcept {
    if (kind != StreamEventKind::RegisteredAddon && kind != StreamEventKind::InterceptedAtMount) {
        return false;
    }
    return type_id == kNetworkDefFileTypeId || anim_detail::ext_is(ext, "mrf");
}

[[nodiscard]] inline const char* stream_event_kind_name(StreamEventKind k) noexcept {
    switch (k) {
        case StreamEventKind::Bound:              return "bound";
        case StreamEventKind::BindFailed:         return "bind_failed";
        case StreamEventKind::InterceptedAtMount: return "intercepted_at_mount";
        case StreamEventKind::RegisteredAddon:    return "registered_addon";
        case StreamEventKind::ReplacedLate:       return "replaced_late";
        case StreamEventKind::SkippedLoaded:      return "skipped_loaded";
        case StreamEventKind::SyncError:          return "sync_error";
        case StreamEventKind::RequestedMapTypes:  return "requested_map_types";
        default:                                  return "unknown";
    }
}

// Optional diagnostic callback fired for Layer 2 streaming bind/intercept/sync events.
using StreamLogFn = void (*)(StreamEventKind kind,
                             const char* asset_path,
                             const char* detail,
                             void* user);

// Single streaming asset discovered under `mods/stream/`.
// `stem` and `ext` are stored lowercase ASCII (`ext` without a leading dot, e.g. "zft").
struct StreamEntry {
    std::string local_utf8_path;
    std::string stem;
    std::string ext;
    std::uintmax_t file_size = 0u;

    // Runtime-bound RAGE9 RawStreamer / strPackfileManager metadata:
    uint32_t file_type_id = kInvalidFileTypeId;
    uint32_t hash32 = 0u;
    uint64_t hash64 = 0u;
    uint16_t raw_entry_idx = kInvalidRawEntryIndex;
    uint32_t str_index = kInvalidStrIndex;
    bool is_resource = false;
    StreamEntryState state = StreamEntryState::Pending;

    [[nodiscard]] bool needs_map_types_request() const noexcept {
        return state == StreamEntryState::RegisteredAddon && is_resource &&
               file_type_id == kMapTypesFileTypeId && valid_stream_index(str_index);
    }
};

struct StreamScanStats {
    std::size_t file_count = 0u;
    std::size_t skipped_ignored = 0u;
    std::size_t skipped_symlinks = 0u;
    std::size_t skipped_long_paths = 0u;
    std::size_t skipped_invalid_paths = 0u;
    std::size_t skipped_stem_collisions = 0u;
    std::uintmax_t total_bytes = 0u;
    bool root_exists = false;
    bool hit_file_limit = false;
    // "stem.ext kept 'winner' skipped 'loser'" — first sorted path wins.
    std::vector<std::string> stem_collisions;
    // `<file>.needs` sidecars (stream_needs.hpp), sorted. Not stream files.
    std::vector<std::string> needs_sidecars;
};

struct StreamCounters {
    uint64_t register_calls_seen = 0u;
    uint64_t mount_intercepts = 0u;
    uint64_t addons_registered = 0u;
    uint64_t late_replacements = 0u;
    uint64_t skipped_loaded = 0u;
    uint64_t bind_failures = 0u;
};

struct StreamStateCounts {
    std::size_t total = 0u;
    std::size_t pending = 0u;
    std::size_t bound_to_raw = 0u;
    std::size_t intercepted_at_mount = 0u;
    std::size_t registered_addon = 0u;
    std::size_t pending_map_types = 0u;
    std::size_t replaced_late = 0u;
    std::size_t skipped_loaded = 0u;
    std::size_t failed = 0u;

    [[nodiscard]] std::size_t active_bound() const noexcept {
        return bound_to_raw + intercepted_at_mount + registered_addon +
               replaced_late + skipped_loaded;
    }
};

// Formats a concise Layer 2 live status label (<= 80 chars) for the vise-menu Extensions submenu.
[[nodiscard]] inline std::string format_layer2_menu_status(const StreamScanStats& st,
                                                           const StreamStateCounts& sc,
                                                           bool hook_active,
                                                           bool hook_failed,
                                                           bool enabled,
                                                           std::size_t clip_dicts = 0u,
                                                           std::size_t network_defs = 0u) {
    const char* hook_str = hook_active ? "active" : (hook_failed ? "failed" : "deferred");
    const std::size_t bound = sc.active_bound();
    const std::size_t total = (sc.total > 0u) ? sc.total : st.file_count;
    char buf[96]{};
    if (!enabled) {
        std::snprintf(buf, sizeof(buf),
                      "L2 Stream: OFF (%s) | %zu bound, %zu failed",
                      hook_str, bound, sc.failed);
    } else {
        std::snprintf(buf, sizeof(buf),
                      "L2 Stream: %s | %zu bound, %zu failed (%zu files)",
                      hook_str, bound, sc.failed, total);
    }
    if (clip_dicts > 0u || network_defs > 0u) {
        char extra[40]{};
        std::snprintf(extra, sizeof(extra), " | cd %zu mv %zu", clip_dicts, network_defs);
        const std::size_t used = std::char_traits<char>::length(buf);
        const std::size_t add = std::char_traits<char>::length(extra);
        if (used + add < 80u) {
            std::memcpy(buf + used, extra, add + 1u);
        }
    }
    if (std::char_traits<char>::length(buf) > 80u) {
        buf[80] = '\0';
    }
    return std::string(buf);
}

struct StreamHash32Key {
    uint32_t file_type_id = kInvalidFileTypeId;
    uint32_t hash32 = 0u;

    [[nodiscard]] bool operator==(const StreamHash32Key&) const noexcept = default;
};

struct StreamHash64Key {
    uint32_t file_type_id = kInvalidFileTypeId;
    uint64_t hash64 = 0u;

    [[nodiscard]] bool operator==(const StreamHash64Key&) const noexcept = default;
};

struct StreamHash32KeyHash {
    [[nodiscard]] std::size_t operator()(const StreamHash32Key& k) const noexcept {
        uint64_t v = (static_cast<uint64_t>(k.file_type_id) << 32u) | static_cast<uint64_t>(k.hash32);
        v ^= v >> 30u;
        v *= 0xBF58476D1CE4E5B9ULL;
        v ^= v >> 27u;
        v *= 0x94D049BB133111EBULL;
        v ^= v >> 31u;
        return static_cast<std::size_t>(v);
    }
};

struct StreamHash64KeyHash {
    [[nodiscard]] std::size_t operator()(const StreamHash64Key& k) const noexcept {
        uint64_t v = k.hash64 ^ (static_cast<uint64_t>(k.file_type_id) * 0x9E3779B97F4A7C15ULL);
        v ^= v >> 30u;
        v *= 0xBF58476D1CE4E5B9ULL;
        v ^= v >> 27u;
        v *= 0x94D049BB133111EBULL;
        v ^= v >> 31u;
        return static_cast<std::size_t>(v);
    }
};

namespace stream_detail {

[[nodiscard]] inline constexpr char to_lower_ascii_char(char ch) noexcept {
    return (ch >= 'A' && ch <= 'Z') ? static_cast<char>(ch + ('a' - 'A')) : ch;
}

[[nodiscard]] inline std::string to_lower_ascii(std::string_view sv) {
    std::string out;
    out.reserve(sv.size());
    for (const char ch : sv) {
        out.push_back(to_lower_ascii_char(ch));
    }
    return out;
}

[[nodiscard]] inline bool is_path_within_root(const std::filesystem::path& candidate,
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

[[nodiscard]] inline bool has_control_chars(std::string_view sv) noexcept {
    for (const char ch : sv) {
        const unsigned char c = static_cast<unsigned char>(ch);
        if (c < 0x20u || c == 0x7Fu) {
            return true;
        }
    }
    return false;
}

[[nodiscard]] inline bool has_parent_traversal_segment(std::string_view sv) noexcept {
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

} // namespace stream_detail

// Returns true for non-streaming documentation/config files ignored under `mods/stream/`
// (README.txt, .txt, .md, .ini). Accepts extensions with or without a leading dot.
[[nodiscard]] inline bool is_ignored_stream_file(std::string_view stem,
                                                 std::string_view ext) {
    if (!ext.empty() && ext.front() == '.') {
        ext.remove_prefix(1u);
    }
    const std::string ext_lower = stream_detail::to_lower_ascii(ext);
    if (ext_lower == "txt" || ext_lower == "md" || ext_lower == "ini") {
        return true;
    }
    const std::string stem_lower = stream_detail::to_lower_ascii(stem);
    if (stem_lower == "readme" && ext_lower.empty()) {
        return true;
    }
    return false;
}

// Returns true when `path`'s immediate parent directory is named `addon` (case-insensitive).
// Files inside an `addon/` directory are brand-new streaming assets registered at the first
// archive mount after the stream hook installs, before stock type files are read.
[[nodiscard]] inline bool is_early_addon_path(std::string_view path) noexcept {
    const auto leaf = path.find_last_of("/\\");
    if (leaf == std::string_view::npos || leaf == 0u || leaf + 1u == path.size()) {
        return false;
    }
    const auto sep = path.find_last_of("/\\", leaf - 1u);
    const auto parent = path.substr(sep + 1u, leaf - (sep + 1u));
    constexpr std::string_view addon = "addon";
    return parent.size() == addon.size() &&
           std::equal(parent.begin(), parent.end(), addon.begin(), [](char a, char b) {
               return a == b || a == b - ('a' - 'A');
           });
}

// `0x` and 16 hex digits as a file name (`0xeee9f6b752ffb582.zmt`) is the number an
// archive lists an asset under. It stands for assets no file can be named after, such
// as the phone's layouts, whose names contain slashes. `stem` is lowercase.
[[nodiscard]] inline bool parse_entry_number_stem(std::string_view stem, uint64_t& out_number) noexcept {
    out_number = 0u;
    if (stem.size() != 18u || stem.substr(0u, 2u) != "0x") {
        return false;
    }
    uint64_t number = 0u;
    for (const char c : stem.substr(2u)) {
        uint64_t digit = 0u;
        if (c >= '0' && c <= '9') {
            digit = static_cast<uint64_t>(c - '0');
        } else if (c >= 'a' && c <= 'f') {
            digit = static_cast<uint64_t>(c - 'a') + 10u;
        } else {
            return false;
        }
        number = (number << 4u) | digit;
    }
    out_number = number;
    return number != 0u;
}

// The key RawStreamer gives a loose file (`GetHash64`): the low 64 bits of MurmurHash3
// x64-128, seed 0, of its lowercase stem. A stock asset is listed under the same number.
[[nodiscard]] constexpr uint64_t stem_hash64(std::string_view stem) noexcept {
    constexpr uint64_t c1 = 0x87c37b91114253d5ULL;
    constexpr uint64_t c2 = 0x4cf5ad432745937fULL;
    const auto rotl = [](uint64_t x, unsigned r) noexcept { return (x << r) | (x >> (64u - r)); };
    const auto fmix = [](uint64_t k) noexcept {
        k ^= k >> 33u;
        k *= 0xff51afd7ed558ccdULL;
        k ^= k >> 33u;
        k *= 0xc4ceb9fe1a85ec53ULL;
        k ^= k >> 33u;
        return k;
    };
    const auto byte = [stem](std::size_t i) noexcept {
        return static_cast<uint64_t>(static_cast<unsigned char>(stem[i]));
    };
    const std::size_t len = stem.size();
    uint64_t h1 = 0u;
    uint64_t h2 = 0u;
    std::size_t i = 0u;
    for (; i + 16u <= len; i += 16u) {
        uint64_t k1 = 0u;
        uint64_t k2 = 0u;
        for (std::size_t b = 0u; b < 8u; ++b) {
            k1 |= byte(i + b) << (8u * b);
            k2 |= byte(i + 8u + b) << (8u * b);
        }
        k1 *= c1;
        k1 = rotl(k1, 31u);
        k1 *= c2;
        h1 ^= k1;
        h1 = rotl(h1, 27u);
        h1 += h2;
        h1 = h1 * 5u + 0x52dce729u;
        k2 *= c2;
        k2 = rotl(k2, 33u);
        k2 *= c1;
        h2 ^= k2;
        h2 = rotl(h2, 31u);
        h2 += h1;
        h2 = h2 * 5u + 0x38495ab5u;
    }
    uint64_t k1 = 0u;
    uint64_t k2 = 0u;
    for (std::size_t b = 0u; i + b < len; ++b) {
        if (b < 8u) {
            k1 |= byte(i + b) << (8u * b);
        } else {
            k2 |= byte(i + b) << (8u * (b - 8u));
        }
    }
    if (len - i > 8u) {
        k2 *= c2;
        k2 = rotl(k2, 33u);
        k2 *= c1;
        h2 ^= k2;
    }
    if (len > i) {
        k1 *= c1;
        k1 = rotl(k1, 31u);
        k1 *= c2;
        h1 ^= k1;
    }
    h1 ^= static_cast<uint64_t>(len);
    h2 ^= static_cast<uint64_t>(len);
    h1 += h2;
    h2 += h1;
    h1 = fmix(h1);
    h2 = fmix(h2);
    return h1 + h2;
}

// Validates a relative filesystem path inside `mods/stream/` and extracts
// lowercase ASCII `out_stem` and `out_ext` (without leading dot).
// Rejects `..` traversal, control characters, empty stems, and extensionless files.
[[nodiscard]] inline bool parse_stream_relative_path(const std::filesystem::path& rel_path,
                                                     std::string& out_stem,
                                                     std::string& out_ext) {
    out_stem.clear();
    out_ext.clear();

    std::string leaf;
    for (const auto& part : rel_path) {
        const auto u8 = part.u8string();
        std::string s(reinterpret_cast<const char*>(u8.data()), u8.size());
        if (s.empty() || s == "." || s == "/" || s == "\\") {
            continue;
        }
        if (s == ".." || stream_detail::has_control_chars(s)) {
            return false;
        }
        leaf = std::move(s);
    }

    if (leaf.empty()) {
        return false;
    }

    const std::size_t dot = leaf.rfind('.');
    if (dot == std::string::npos || dot == 0u || dot + 1u >= leaf.size()) {
        return false;
    }

    out_stem = stream_detail::to_lower_ascii(std::string_view(leaf).substr(0u, dot));
    out_ext  = stream_detail::to_lower_ascii(std::string_view(leaf).substr(dot + 1u));
    return !out_stem.empty() && !out_ext.empty();
}

// Thread-safe Layer 2 index of single streaming asset files under `mods/stream/`.
// Provides O(1) lookup by `(file_type_id, hash32)` and `(file_type_id, hash64)`
// under `std::shared_mutex` for lock-free-contended reads during packfile mounting.
// A mount can be nested inside a native streaming call. Give one caller the
// sync pass without blocking a competing tick, mount, or recursive call.
class StreamSyncGuard {
public:
    explicit StreamSyncGuard(std::atomic_flag& syncing) noexcept
        : syncing_(syncing), acquired_(!syncing_.test_and_set(std::memory_order_acquire)) {}
    ~StreamSyncGuard() noexcept {
        if (acquired_) {
            syncing_.clear(std::memory_order_release);
        }
    }

    explicit operator bool() const noexcept { return acquired_; }
    StreamSyncGuard(const StreamSyncGuard&) = delete;
    StreamSyncGuard& operator=(const StreamSyncGuard&) = delete;

private:
    std::atomic_flag& syncing_;
    bool acquired_;
};

class StreamIndex {
public:
    [[nodiscard]] StreamSyncGuard try_sync() noexcept { return StreamSyncGuard(syncing_); }

    StreamIndex() = default;

    void set_enabled(bool enabled) noexcept {
        enabled_.store(enabled, std::memory_order_release);
    }

    [[nodiscard]] bool enabled() const noexcept {
        return enabled_.load(std::memory_order_acquire);
    }

    // Fast lock-free check used by the 0x0258E220 detour to skip work when no
    // stream overrides are currently bound to RawStreamer.
    [[nodiscard]] bool has_bound_entries() const noexcept {
        return bound_count_.load(std::memory_order_acquire) > 0u;
    }

    [[nodiscard]] uint64_t generation() const noexcept {
        return generation_.load(std::memory_order_acquire);
    }

    // Scans `stream_root` (loose `mods/stream/` wins) followed by `extra_roots`
    // (e.g. active `packages/<id>/stream/` in `(load_order, id)` order), and
    // atomically swaps the active entry table.
    // Newly scanned entries start in `StreamEntryState::Pending` until bound to RawStreamer.
    StreamScanStats scan(const std::filesystem::path& stream_root,
                         std::size_t max_files = 65536u,
                         const std::vector<std::filesystem::path>& extra_roots = {}) {
        StreamScanStats stats{};
        struct ScannedStream {
            StreamEntry entry;
            std::size_t root_order = 0u;
        };
        std::vector<ScannedStream> scanned;
        std::vector<StreamEntry> next_entries;

        std::error_code primary_ec;
        const std::filesystem::path abs_primary = std::filesystem::weakly_canonical(stream_root, primary_ec);
        const std::filesystem::path primary_root = primary_ec ? stream_root : abs_primary;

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
                const auto& dir_entry = *it;
                std::error_code entry_ec;

                if (dir_entry.is_symlink(entry_ec) && !entry_ec) {
                    ++stats.skipped_symlinks;
                    it.disable_recursion_pending();
                    it.increment(ec);
                    continue;
                }

                if (dir_entry.is_directory(entry_ec) && !entry_ec) {
                    const auto u8_dir = dir_entry.path().filename().u8string();
                    const std::string dir_lower = stream_detail::to_lower_ascii(
                        std::string_view(reinterpret_cast<const char*>(u8_dir.data()), u8_dir.size()));
                    if (dir_lower == ".disabled") {
                        it.disable_recursion_pending();
                    }
                    it.increment(ec);
                    continue;
                }

                if (dir_entry.is_regular_file(entry_ec) && !entry_ec) {
                    if (scanned.size() >= max_files) {
                        stats.hit_file_limit = true;
                        break;
                    }

                    const std::filesystem::path full_path = dir_entry.path();
                    if (!stream_detail::is_path_within_root(full_path, scan_root)) {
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

                    std::string stem;
                    std::string ext;
                    if (!parse_stream_relative_path(rel, stem, ext)) {
                        // Check if it is an ignored extensionless README vs invalid path
                        const auto u8_name = full_path.filename().u8string();
                        const std::string leaf_name(
                            reinterpret_cast<const char*>(u8_name.data()), u8_name.size());
                        if (is_ignored_stream_file(leaf_name, "")) {
                            ++stats.skipped_ignored;
                        } else {
                            ++stats.skipped_invalid_paths;
                        }
                        it.increment(ec);
                        continue;
                    }

                    if (is_ignored_stream_file(stem, ext)) {
                        ++stats.skipped_ignored;
                        it.increment(ec);
                        continue;
                    }

                    const auto u8_full = full_path.u8string();
                    std::string utf8_local(
                        reinterpret_cast<const char*>(u8_full.data()), u8_full.size());

                    if (ext == kNeedsSidecarExt) {
                        if (stats.needs_sidecars.size() < max_files) {
                            stats.needs_sidecars.push_back(std::move(utf8_local));
                        }
                        it.increment(ec);
                        continue;
                    }

                    if (utf8_local.empty() ||
                        stream_detail::has_control_chars(utf8_local) ||
                        stream_detail::has_parent_traversal_segment(utf8_local)) {
                        ++stats.skipped_invalid_paths;
                        it.increment(ec);
                        continue;
                    }

#if defined(_WIN32) && !defined(PENGVIN_NATIVE)
                    if (utf8_local.size() > kStreamMaxPathBytes) {
#else
                    // PengVIn: RawStreamer gets the path the title sees the file at (stream_hook.cpp).
                    if (platform::title_path_bytes(utf8_local) > kStreamMaxPathBytes) {
#endif
                        ++stats.skipped_long_paths;
                        it.increment(ec);
                        continue;
                    }

                    std::error_code size_ec;
                    const std::uintmax_t fsize = dir_entry.file_size(size_ec);
                    const std::uintmax_t valid_size = size_ec ? 0u : fsize;

                    StreamEntry item{};
                    item.local_utf8_path = std::move(utf8_local);
                    item.stem = std::move(stem);
                    item.ext = std::move(ext);
                    item.file_size = valid_size;
                    item.state = StreamEntryState::Pending;
                    scanned.push_back(ScannedStream{std::move(item), root_order});
                }

                it.increment(ec);
                if (ec) {
                    ec.clear();
                    break;
                }
            }
        };

        scan_one_root(stream_root, 0u, false);
        for (std::size_t i = 0u; i < extra_roots.size() && !stats.hit_file_limit; ++i) {
            scan_one_root(extra_roots[i], i + 1u, true);
        }

        if (!stats.root_exists) {
            std::unique_lock lock(mutex_);
            entries_.clear();
            hash32_map_.clear();
            hash64_map_.clear();
            bound_count_.store(0u, std::memory_order_release);
            generation_.fetch_add(1u, std::memory_order_acq_rel);
            last_stats_ = stats;
            stream_root_ = primary_root;
            return stats;
        }

        // Loose `mods/stream/` wins over packages; earlier packages win over later
        // packages; lexicographically first path breaks ties within a root.
        std::sort(scanned.begin(), scanned.end(),
                  [](const ScannedStream& a, const ScannedStream& b) {
                      if (a.root_order != b.root_order) {
                          return a.root_order < b.root_order;
                      }
                      return a.entry.local_utf8_path < b.entry.local_utf8_path;
                  });

        // One asset from two packs (packA/foo.zcd and packB/foo.zcd), loose vs package, or
        // by its name and by its number (vehiclecontent.zmt and 0xfbdbcf412c1e487f.zmt,
        // both of which would replace the slot): highest-precedence path wins; the rest
        // are skipped and named.
        {
            std::unordered_map<std::string, std::size_t> winners;
            next_entries.reserve(scanned.size());
            winners.reserve(scanned.size());
            for (auto& row : scanned) {
                auto& item = row.entry;
                uint64_t number = 0u;
                if (!parse_entry_number_stem(item.stem, number)) {
                    number = stem_hash64(item.stem);
                }
                std::string ident = std::to_string(number);
                ident.push_back('\n');
                ident.append(item.ext);
                const auto found = winners.find(ident);
                if (found != winners.end()) {
                    ++stats.skipped_stem_collisions;
                    if (stats.stem_collisions.size() < 32u) {
                        const auto& kept = next_entries[found->second].local_utf8_path;
                        std::string note;
                        note.reserve(item.stem.size() + item.ext.size() + kept.size() +
                                     item.local_utf8_path.size() + 24u);
                        note.append(item.stem);
                        note.push_back('.');
                        note.append(item.ext);
                        note.append(" kept '");
                        note.append(kept);
                        note.append("' skipped '");
                        note.append(item.local_utf8_path);
                        note.push_back('\'');
                        stats.stem_collisions.push_back(std::move(note));
                    }
                    continue;
                }
                winners.emplace(std::move(ident), next_entries.size());
                stream_detail::add_bytes_saturating(stats.total_bytes, item.file_size);
                next_entries.push_back(std::move(item));
            }
        }

        // Keep `entries_` sorted by `local_utf8_path` so pending map-types
        // lookup via `std::lower_bound` stays valid across rescans.
        std::sort(next_entries.begin(), next_entries.end(),
                  [](const StreamEntry& a, const StreamEntry& b) {
                      return a.local_utf8_path < b.local_utf8_path;
                  });

        stats.file_count = next_entries.size();
        std::sort(stats.needs_sidecars.begin(), stats.needs_sidecars.end());

        {
            std::unique_lock lock(mutex_);
            entries_.swap(next_entries);
            hash32_map_.clear();
            hash64_map_.clear();
            bound_count_.store(0u, std::memory_order_release);
            // An unchanged type file can have a native slot before the first
            // title-thread sync. Keep that request pending across a rescan.
            for (const auto& previous : next_entries) {
                if (!previous.needs_map_types_request()) {
                    continue;
                }
                const auto current = std::lower_bound(entries_.begin(), entries_.end(), previous.local_utf8_path,
                    [](const StreamEntry& entry, const std::string& path) {
                        return entry.local_utf8_path < path;
                    });
                if (current == entries_.end() || current->local_utf8_path != previous.local_utf8_path ||
                    current->file_size != previous.file_size) {
                    continue;
                }
                const auto i = static_cast<std::size_t>(current - entries_.begin());
                if (bind_entry_locked(i, previous.raw_entry_idx, previous.file_type_id,
                                      previous.hash32, previous.hash64, previous.is_resource)) {
                    current->state = previous.state;
                    current->str_index = previous.str_index;
                }
            }
            generation_.fetch_add(1u, std::memory_order_acq_rel);
            last_stats_ = stats;
            stream_root_ = primary_root;
        }
        return stats;
    }

    // Manually adds a pending stream entry (useful for unit tests and tools).
    // Returns the new entry index via `out_entry_idx` if provided.
    bool add_entry(std::string local_utf8_path,
                   std::string_view stem,
                   std::string_view ext,
                   std::uintmax_t file_size = 0u,
                   std::size_t* out_entry_idx = nullptr) {
        if (local_utf8_path.empty() ||
            local_utf8_path.size() > kStreamMaxPathBytes ||
            stream_detail::has_control_chars(local_utf8_path) ||
            stream_detail::has_parent_traversal_segment(local_utf8_path)) {
            return false;
        }
        if (!ext.empty() && ext.front() == '.') {
            ext.remove_prefix(1u);
        }
        if (stem.empty() || ext.empty() ||
            stem.find_first_of("/\\") != std::string_view::npos ||
            ext.find_first_of("/\\.") != std::string_view::npos ||
            stream_detail::has_control_chars(stem) ||
            stream_detail::has_control_chars(ext) ||
            is_ignored_stream_file(stem, ext)) {
            return false;
        }

        StreamEntry item{};
        item.local_utf8_path = std::move(local_utf8_path);
        item.stem = stream_detail::to_lower_ascii(stem);
        item.ext = stream_detail::to_lower_ascii(ext);
        item.file_size = file_size;
        item.state = StreamEntryState::Pending;

        std::unique_lock lock(mutex_);
        const std::size_t idx = entries_.size();
        entries_.push_back(std::move(item));
        last_stats_.file_count = entries_.size();
        stream_detail::add_bytes_saturating(last_stats_.total_bytes, file_size);
        if (out_entry_idx != nullptr) {
            *out_entry_idx = idx;
        }
        return true;
    }

    // Binds an entry to its RawStreamer handle and RAGE9 streaming hashes,
    // indexing it in the O(1) `(file_type_id, hash32)` and `(file_type_id, hash64)` maps.
    bool bind_entry(std::size_t entry_idx,
                    uint16_t raw_entry_idx,
                    uint32_t file_type_id,
                    uint32_t hash32,
                    uint64_t hash64,
                    bool is_resource) {
        if (raw_entry_idx == kInvalidRawEntryIndex || file_type_id >= kInvalidFileTypeId) {
            return false;
        }
        std::unique_lock lock(mutex_);
        return bind_entry_locked(entry_idx, raw_entry_idx, file_type_id, hash32, hash64, is_resource);
    }

    // Generation-checked bind to guard against concurrent hot-rescan.
    bool bind_entry_if_generation(uint64_t expected_generation,
                                  std::size_t entry_idx,
                                  uint16_t raw_entry_idx,
                                  uint32_t file_type_id,
                                  uint32_t hash32,
                                  uint64_t hash64,
                                  bool is_resource) {
        if (raw_entry_idx == kInvalidRawEntryIndex || file_type_id >= kInvalidFileTypeId) {
            return false;
        }
        std::unique_lock lock(mutex_);
        if (generation_.load(std::memory_order_acquire) != expected_generation) {
            return false;
        }
        return bind_entry_locked(entry_idx, raw_entry_idx, file_type_id, hash32, hash64, is_resource);
    }

    void mark_entry_state(std::size_t entry_idx,
                          StreamEntryState state,
                          uint32_t str_index = kInvalidStrIndex) {
        std::unique_lock lock(mutex_);
        if (entry_idx >= entries_.size()) {
            return;
        }
        entries_[entry_idx].state = state;
        if (str_index != kInvalidStrIndex) {
            entries_[entry_idx].str_index = str_index;
        }
    }

    void mark_entry_state_if_generation(uint64_t expected_generation,
                                        std::size_t entry_idx,
                                        StreamEntryState state,
                                        uint32_t str_index = kInvalidStrIndex) {
        std::unique_lock lock(mutex_);
        if (generation_.load(std::memory_order_acquire) != expected_generation ||
            entry_idx >= entries_.size()) {
            return;
        }
        entries_[entry_idx].state = state;
        if (str_index != kInvalidStrIndex) {
            entries_[entry_idx].str_index = str_index;
        }
    }

    // O(1) thread-safe lookup by `(file_type_id, hash32)`.
    [[nodiscard]] bool lookup_by_hash32(uint32_t file_type_id,
                                        uint32_t hash32,
                                        uint16_t* out_raw_entry_idx = nullptr,
                                        std::size_t* out_entry_idx = nullptr) const {
        if (!enabled_.load(std::memory_order_acquire) ||
            file_type_id >= kInvalidFileTypeId || hash32 == 0u) {
            return false;
        }
        std::shared_lock lock(mutex_);
        const auto it = hash32_map_.find(StreamHash32Key{file_type_id, hash32});
        if (it == hash32_map_.end() || it->second >= entries_.size()) {
            return false;
        }
        const auto& entry = entries_[it->second];
        if (entry.raw_entry_idx == kInvalidRawEntryIndex || entry.state == StreamEntryState::Failed) {
            return false;
        }
        if (out_raw_entry_idx != nullptr) {
            *out_raw_entry_idx = entry.raw_entry_idx;
        }
        if (out_entry_idx != nullptr) {
            *out_entry_idx = it->second;
        }
        return true;
    }

    // O(1) thread-safe lookup by `(file_type_id, hash64)`.
    [[nodiscard]] bool lookup_by_hash64(uint32_t file_type_id,
                                        uint64_t hash64,
                                        uint16_t* out_raw_entry_idx = nullptr,
                                        std::size_t* out_entry_idx = nullptr) const {
        if (!enabled_.load(std::memory_order_acquire) ||
            file_type_id >= kInvalidFileTypeId || hash64 == 0u) {
            return false;
        }
        std::shared_lock lock(mutex_);
        const auto it = hash64_map_.find(StreamHash64Key{file_type_id, hash64});
        if (it == hash64_map_.end() || it->second >= entries_.size()) {
            return false;
        }
        const auto& entry = entries_[it->second];
        if (entry.raw_entry_idx == kInvalidRawEntryIndex || entry.state == StreamEntryState::Failed) {
            return false;
        }
        if (out_raw_entry_idx != nullptr) {
            *out_raw_entry_idx = entry.raw_entry_idx;
        }
        if (out_entry_idx != nullptr) {
            *out_entry_idx = it->second;
        }
        return true;
    }

    // Single-lock O(1) lookup used inside the RegisterStreamingFile detour:
    // prefers `(file_type_id, hash64)` and falls back to `(file_type_id, hash32)`.
    [[nodiscard]] bool lookup_override(uint32_t file_type_id,
                                       uint32_t hash32,
                                       uint64_t hash64,
                                       uint16_t* out_raw_entry_idx = nullptr,
                                       std::size_t* out_entry_idx = nullptr,
                                       std::string* out_local_path = nullptr,
                                       uint64_t* out_generation = nullptr,
                                       bool* out_resource = nullptr) const {
        if (!enabled_.load(std::memory_order_acquire) ||
            file_type_id >= kInvalidFileTypeId ||
            bound_count_.load(std::memory_order_acquire) == 0u) {
            return false;
        }

        std::shared_lock lock(mutex_);
        std::size_t matched_idx = entries_.size();

        if (hash64 != 0u) {
            const auto it64 = hash64_map_.find(StreamHash64Key{file_type_id, hash64});
            if (it64 != hash64_map_.end()) {
                matched_idx = it64->second;
            }
        }
        if (matched_idx >= entries_.size() && hash32 != 0u) {
            const auto it32 = hash32_map_.find(StreamHash32Key{file_type_id, hash32});
            if (it32 != hash32_map_.end()) {
                matched_idx = it32->second;
            }
        }

        if (matched_idx >= entries_.size()) {
            return false;
        }

        const auto& entry = entries_[matched_idx];
        if (entry.raw_entry_idx == kInvalidRawEntryIndex || entry.state == StreamEntryState::Failed) {
            return false;
        }
        if (out_raw_entry_idx != nullptr) {
            *out_raw_entry_idx = entry.raw_entry_idx;
        }
        if (out_entry_idx != nullptr) {
            *out_entry_idx = matched_idx;
        }
        if (out_local_path != nullptr) {
            *out_local_path = entry.local_utf8_path;
        }
        if (out_resource != nullptr) {
            *out_resource = entry.is_resource;
        }
        if (out_generation != nullptr) {
            *out_generation = generation_.load(std::memory_order_acquire);
        }
        return true;
    }

    [[nodiscard]] std::vector<StreamEntry> snapshot_entries(uint64_t* out_generation = nullptr) const {
        std::shared_lock lock(mutex_);
        if (out_generation != nullptr) {
            *out_generation = generation_.load(std::memory_order_acquire);
        }
        return entries_;
    }

    [[nodiscard]] bool get_entry(std::size_t entry_idx, StreamEntry& out_entry,
                                 const uint64_t* expected_generation = nullptr) const {
        std::shared_lock lock(mutex_);
        if (entry_idx >= entries_.size() ||
            (expected_generation != nullptr && generation_.load(std::memory_order_relaxed) != *expected_generation)) {
            return false;
        }
        out_entry = entries_[entry_idx];
        return true;
    }

    [[nodiscard]] std::size_t size() const {
        std::shared_lock lock(mutex_);
        return entries_.size();
    }

    [[nodiscard]] StreamScanStats stats() const {
        std::shared_lock lock(mutex_);
        return last_stats_;
    }

    [[nodiscard]] std::filesystem::path stream_root() const {
        std::shared_lock lock(mutex_);
        return stream_root_;
    }

    [[nodiscard]] StreamStateCounts state_counts() const {
        StreamStateCounts out{};
        std::shared_lock lock(mutex_);
        out.total = entries_.size();
        for (const auto& e : entries_) {
            switch (e.state) {
                case StreamEntryState::Pending:            ++out.pending; break;
                case StreamEntryState::BoundToRaw:         ++out.bound_to_raw; break;
                case StreamEntryState::InterceptedAtMount: ++out.intercepted_at_mount; break;
                case StreamEntryState::RegisteredAddon:
                    ++out.registered_addon;
                    if (e.needs_map_types_request()) {
                        ++out.pending_map_types;
                    }
                    break;
                case StreamEntryState::RequestedMapTypes:  ++out.registered_addon; break;
                case StreamEntryState::ReplacedLate:       ++out.replaced_late; break;
                case StreamEntryState::SkippedLoaded:      ++out.skipped_loaded; break;
                case StreamEntryState::Failed:             ++out.failed; break;
                default: break;
            }
        }
        return out;
    }

    [[nodiscard]] StreamCounters counters() const noexcept {
        StreamCounters out{};
        out.register_calls_seen = register_calls_seen_.load(std::memory_order_relaxed);
        out.mount_intercepts    = mount_intercepts_.load(std::memory_order_relaxed);
        out.addons_registered   = addons_registered_.load(std::memory_order_relaxed);
        out.late_replacements   = late_replacements_.load(std::memory_order_relaxed);
        out.skipped_loaded      = skipped_loaded_.load(std::memory_order_relaxed);
        out.bind_failures       = bind_failures_.load(std::memory_order_relaxed);
        return out;
    }

    void record_register_call() noexcept {
        register_calls_seen_.fetch_add(1u, std::memory_order_relaxed);
    }

    void record_mount_intercept() noexcept {
        mount_intercepts_.fetch_add(1u, std::memory_order_relaxed);
    }

    void record_addon_registered() noexcept {
        addons_registered_.fetch_add(1u, std::memory_order_relaxed);
    }

    void record_late_replacement() noexcept {
        late_replacements_.fetch_add(1u, std::memory_order_relaxed);
    }

    void record_skipped_loaded() noexcept {
        skipped_loaded_.fetch_add(1u, std::memory_order_relaxed);
    }

    void record_bind_failure() noexcept {
        bind_failures_.fetch_add(1u, std::memory_order_relaxed);
    }

    void reset_counters() noexcept {
        register_calls_seen_.store(0u, std::memory_order_relaxed);
        mount_intercepts_.store(0u, std::memory_order_relaxed);
        addons_registered_.store(0u, std::memory_order_relaxed);
        late_replacements_.store(0u, std::memory_order_relaxed);
        skipped_loaded_.store(0u, std::memory_order_relaxed);
        bind_failures_.store(0u, std::memory_order_relaxed);
    }

private:
    bool bind_entry_locked(std::size_t entry_idx,
                           uint16_t raw_entry_idx,
                           uint32_t file_type_id,
                           uint32_t hash32,
                           uint64_t hash64,
                           bool is_resource) {
        if (entry_idx >= entries_.size() || (hash32 == 0u && hash64 == 0u)) {
            return false;
        }
        auto& entry = entries_[entry_idx];
        const bool was_bound = (entry.raw_entry_idx != kInvalidRawEntryIndex);
        if (was_bound) {
            if (entry.hash32 != 0u) {
                const auto old32 = hash32_map_.find(StreamHash32Key{entry.file_type_id, entry.hash32});
                if (old32 != hash32_map_.end() && old32->second == entry_idx) {
                    hash32_map_.erase(old32);
                }
            }
            if (entry.hash64 != 0u) {
                const auto old64 = hash64_map_.find(StreamHash64Key{entry.file_type_id, entry.hash64});
                if (old64 != hash64_map_.end() && old64->second == entry_idx) {
                    hash64_map_.erase(old64);
                }
            }
        }

        entry.raw_entry_idx = raw_entry_idx;
        entry.file_type_id = file_type_id;
        entry.hash32 = hash32;
        entry.hash64 = hash64;
        entry.is_resource = is_resource;
        if (entry.state == StreamEntryState::Pending || entry.state == StreamEntryState::Failed) {
            entry.state = StreamEntryState::BoundToRaw;
        }

        // Mounting registers a file under its own name, so one named after an asset's
        // number would become a new asset there and the stock one would be missing.
        // Those files stay out of the mount lookup and wait for the later sync.
        if (uint64_t number = 0u; !parse_entry_number_stem(entry.stem, number)) {
            if (hash32 != 0u) {
                hash32_map_[StreamHash32Key{file_type_id, hash32}] = entry_idx;
            }
            if (hash64 != 0u) {
                hash64_map_[StreamHash64Key{file_type_id, hash64}] = entry_idx;
            }
        }
        if (!was_bound) {
            bound_count_.fetch_add(1u, std::memory_order_release);
        }
        return true;
    }

    std::atomic_flag syncing_{};
    mutable std::shared_mutex mutex_{};
    std::vector<StreamEntry> entries_{};
    std::unordered_map<StreamHash32Key, std::size_t, StreamHash32KeyHash> hash32_map_{};
    std::unordered_map<StreamHash64Key, std::size_t, StreamHash64KeyHash> hash64_map_{};
    StreamScanStats last_stats_{};
    std::filesystem::path stream_root_{};

    std::atomic<bool> enabled_{true};
    std::atomic<uint32_t> bound_count_{0u};
    std::atomic<uint64_t> generation_{0u};

    mutable std::atomic<uint64_t> register_calls_seen_{0u};
    mutable std::atomic<uint64_t> mount_intercepts_{0u};
    mutable std::atomic<uint64_t> addons_registered_{0u};
    mutable std::atomic<uint64_t> late_replacements_{0u};
    mutable std::atomic<uint64_t> skipped_loaded_{0u};
    mutable std::atomic<uint64_t> bind_failures_{0u};
};

// ---------------------------------------------------------------------------
// Portable Layer 2 sync planner & mockable StreamRouter (zero <Windows.h>)
//
// Shared decision logic between live Win64 `StreamHook` and cross-platform
// unit tests in `vfs_tests.cpp`.
// ---------------------------------------------------------------------------

enum class StreamSyncAction : uint8_t {
    None = 0,
    RegisterAddon = 1, // local_idx == 0x3FFFFF -> call original RegisterStreamingFile
    ReplaceLate = 2,   // existing && !IsLoaded -> SetObjectHandle + SetResourceFlag
    SkipLoaded = 3,    // existing && IsLoaded  -> never mutate (avoids 0x0258E3B2 int3!)
};

struct StreamSyncPlan {
    StreamSyncAction action = StreamSyncAction::None;
    uint32_t local_idx = kInvalidLocalSlot;
    uint32_t str_index = kInvalidStrIndex;
};

[[nodiscard]] inline StreamSyncPlan plan_stream_sync(uint32_t local_idx,
                                                     uint32_t str_index,
                                                     bool is_loaded) noexcept {
    StreamSyncPlan plan{};
    plan.local_idx = local_idx;
    plan.str_index = str_index;
    if (local_idx == kInvalidLocalSlot) {
        plan.action = StreamSyncAction::RegisterAddon;
    } else if (str_index == kInvalidStrIndex) {
        plan.action = StreamSyncAction::None;
    } else if (!is_loaded) {
        plan.action = StreamSyncAction::ReplaceLate;
    } else {
        plan.action = StreamSyncAction::SkipLoaded;
    }
    return plan;
}

struct StreamAssetMeta {
    uint32_t file_type_id = kInvalidFileTypeId;
    uint32_t hash32 = 0u;
    uint64_t hash64 = 0u;
    bool is_resource = false;
    uint32_t resource_version = 0x100u; // Outside the two-nibble RSC8 version.
};

// VI 1.0.2.1 `fiDevice::GetDevice` (RVA 0x0096860C) routes `G:`/`g:` paths
// to `fiDeviceDirectStorage` (0x078F5E80), whose `GetResourceInfo` only checks
// an in-memory package table and leaves loose host headers empty (`rsc=0`).
// `fiDeviceLocal::FixName` (RVA 0x011348F0 -> 0x054F8A70) natively strips the
// leading `'x'` from `"xg:"`, so passing `"xg:\..."` to `RawStreamer` bypasses
// the `g:` DirectStorage branch, resolves `fiDeviceLocal` (0x078F5EB0), and
// opens `"g:\..."` via Win32 `CreateFileW` / `GetFileAttributesExW`.
[[nodiscard]] inline std::string raw_streamer_path_for_local_file(std::string_view local_utf8_path) {
    constexpr std::size_t kRawStreamerMaxChars = 255u;
    if (local_utf8_path.size() >= 3u &&
        (local_utf8_path[0] == 'G' || local_utf8_path[0] == 'g') &&
        local_utf8_path[1] == ':' &&
        (local_utf8_path[2] == '\\' || local_utf8_path[2] == '/') &&
        local_utf8_path.size() + 1u <= kRawStreamerMaxChars) {
        std::string out;
        out.reserve(local_utf8_path.size() + 1u);
        out.push_back('x');
        out.push_back('g');
        out.append(local_utf8_path.substr(1u));
        return out;
    }
    return std::string(local_utf8_path);
}

[[nodiscard]] inline const char* unreadable_resource_error(std::string_view path) noexcept {
    if (path.starts_with("G:") || path.starts_with("g:")) {
        return "RawStreamer returned rsc=0 (unreadable resource header). VI reserves drive G: "
               "for its internal Xbox package device. Move the runner folder to C:, D:, E: or F:.";
    }
    return "RawStreamer returned rsc=0 (unreadable resource header). Check the file and runner path.";
}

// A valid raw index does not imply GetResourceInfo could read the header.
// Reject before publishing either hash so mount and late replacement agree.
[[nodiscard]] inline const char* resource_bind_error(const StreamEntry& entry,
                                                     const StreamAssetMeta& raw) {
    if (raw.is_resource) {
        return nullptr;
    }
    bool required = entry.is_resource || raw.file_type_id == kDrawableType || raw.file_type_id == 4u ||
                    is_mount_only_stream_type(raw.file_type_id) || raw.file_type_id == kMapTypesFileTypeId ||
                    raw.file_type_id == kClipDictFileTypeId || raw.file_type_id == kFrameFilterFileTypeId ||
                    raw.file_type_id == kMotionMatcherFileTypeId;
    // Not .zmt: the title keeps many of those as plain RBF0/PSIN data (its phone layouts,
    // say), for which rsc=0 is right. One that starts with RSC8 is still caught below.
    for (const auto ext : {"zdd", "ztd", "zdr", "zbn", "zcd", "zft", "zpt",
                           "zvr", "zmap", "ztyp", "zfd", "zmmd"}) {
        required = required || anim_detail::ext_is(entry.ext, ext);
    }
    const auto& path = entry.local_utf8_path;
    if (!required) {
        // Also recognize RSC8 files with an extension outside the known catalog.
        std::ifstream file(std::filesystem::path(std::u8string(
            reinterpret_cast<const char8_t*>(path.data()), path.size())), std::ios::binary);
        char magic[4]{};
        if (!file.read(magic, sizeof(magic))) {
            // Nothing says that a .zmt is raw if it cannot be read.
            return anim_detail::ext_is(entry.ext, "zmt") ? unreadable_resource_error(path) : nullptr;
        }
        if (std::memcmp(magic, "RSC8", 4u) != 0) {
            return nullptr;
        }
    }
    return unreadable_resource_error(path);
}

inline void apply_entry_number(std::string_view stem, StreamAssetMeta& meta) noexcept {
    uint64_t number = 0u;
    if (parse_entry_number_stem(stem, number)) {
        meta.hash32 = 0u;
        meta.hash64 = number;
    }
}

// `addon/0x<16 hex digits>.<ext>` is a new asset known only by its number, such as an
// archive tool's add line. It is registered under that number instead of its file name.
[[nodiscard]] inline bool is_numbered_addon(const StreamEntry& entry) noexcept {
    uint64_t number = 0u;
    return parse_entry_number_stem(entry.stem, number) && is_early_addon_path(entry.local_utf8_path);
}

[[nodiscard]] inline bool matches_map_override(const StreamAssetMeta& stock,
                                               const StreamAssetMeta& loose) noexcept {
    // Both stores return true from the streaming module's UsesHash64 slot.
    return stock.file_type_id == loose.file_type_id &&
           stock.hash64 != 0u && stock.hash64 == loose.hash64 &&
           stock.is_resource && loose.is_resource &&
           stock.resource_version < 0x100u && stock.resource_version == loose.resource_version;
}

struct StreamSyncSummary {
    std::size_t bound_now = 0u;
    std::size_t addons_registered = 0u;
    std::size_t map_types_requested = 0u;
    std::size_t late_replacements = 0u;
    std::size_t skipped_loaded = 0u;
    std::size_t failures = 0u;
    std::size_t not_ready = 0u;
    bool contended = false;
    const char* map_types_not_ready_reason = nullptr;
};

enum class MapTypesRequestResult {
    Requested,
    NotReady,
    Failed,
};

// Optional rich result returned by live `seh_request_map_types` (POD / noexcept-safe
// for MSVC SEH blocks). `request_registered_map_types` accepts either plain
// `MapTypesRequestResult` or `MapTypesRequestDetail`.
struct MapTypesRequestDetail {
    MapTypesRequestResult result = MapTypesRequestResult::Failed;
    const char* reason = nullptr;
    char detail[192]{};
};

// Run on the title thread after reconciliation so all companion drawables have
// been registered before MapTypesStore starts resolving archetypes.
template <typename Request, typename Log>
void request_registered_map_types(StreamIndex& index, StreamSyncSummary& summary,
                                  Request&& request, Log&& log) {
    uint64_t gen = 0u;
    const auto entries = index.snapshot_entries(&gen);
    for (std::size_t i = 0u; i < entries.size(); ++i) {
        const auto& entry = entries[i];
        if (entry.state == StreamEntryState::RegisteredAddon &&
            entry.file_type_id == kMapTypesFileTypeId &&
            valid_stream_index(entry.str_index) && !entry.is_resource) {
            index.mark_entry_state_if_generation(gen, i, StreamEntryState::Failed);
            ++summary.failures;
            log(StreamEventKind::SyncError, entry.local_utf8_path.c_str(),
                "registered MapTypesStore add-on has rsc=0 (unreadable RSC8 resource header); cannot request archetype");
            continue;
        }
        if (!entry.needs_map_types_request()) {
            continue;
        }
        MapTypesRequestResult outcome = MapTypesRequestResult::Failed;
        const char* not_ready_reason = nullptr;
        const char* message = nullptr;
        auto raw = request(entry.str_index);
        if constexpr (std::is_same_v<std::decay_t<decltype(raw)>, MapTypesRequestDetail>) {
            outcome = raw.result;
            not_ready_reason = raw.reason;
            if (raw.detail[0] != '\0') {
                message = raw.detail;
            }
        } else {
            outcome = raw;
        }
        switch (outcome) {
            case MapTypesRequestResult::Requested:
                index.mark_entry_state_if_generation(
                    gen, i, StreamEntryState::RequestedMapTypes, entry.str_index);
                ++summary.map_types_requested;
                log(StreamEventKind::RequestedMapTypes, entry.local_utf8_path.c_str(),
                    message != nullptr ? message : "requested a permanent MapTypesStore reference");
                break;
            case MapTypesRequestResult::NotReady:
                ++summary.not_ready;
                if (summary.map_types_not_ready_reason == nullptr &&
                    not_ready_reason != nullptr && not_ready_reason[0] != '\0') {
                    summary.map_types_not_ready_reason = not_ready_reason;
                }
                break;
            case MapTypesRequestResult::Failed:
                index.mark_entry_state_if_generation(gen, i, StreamEntryState::Failed);
                ++summary.failures;
                log(StreamEventKind::SyncError, entry.local_utf8_path.c_str(),
                    message != nullptr ? message : "failed to request the registered MapTypesStore resource");
                break;
        }
    }
}

// A startup pass snapshots the index once. Each subsequent mount checks only the
// entries whose streaming modules were unavailable in that generation.
class EarlyAddonRetry {
public:
    [[nodiscard]] bool prepared(const StreamIndex& index) const noexcept {
        return prepared_ && generation_ == index.generation();
    }

    template <typename Reconcile>
    void reconcile(const StreamIndex& index, Reconcile&& reconcile_entry) {
        if (!prepared(index)) {
            pending_.clear();
            const auto snapshot = index.snapshot_entries(&generation_);
            for (std::size_t i = 0u; i < snapshot.size(); ++i) {
                if (is_early_addon_path(snapshot[i].local_utf8_path) &&
                    reconcile_entry(generation_, i, snapshot[i])) {
                    pending_.push_back(i);
                }
            }
            prepared_ = true;
            return;
        }

        StreamEntry entry{};
        std::erase_if(pending_, [&](std::size_t i) {
            return !index.get_entry(i, entry, &generation_) ||
                   !reconcile_entry(generation_, i, entry);
        });
    }

private:
    uint64_t generation_ = 0u;
    std::vector<std::size_t> pending_{};
    bool prepared_ = false;
};

// Mockable abstraction over RAGE9 RawStreamer / fiCollection / strPackfileManager.
class IStreamBackend {
public:
    virtual ~IStreamBackend() = default;

    // RawStreamer::GetEntryIndex + metadata queries (returns kInvalidRawEntryIndex on failure).
    virtual uint16_t bind_raw_file(const char* local_utf8_path,
                                   StreamAssetMeta& out_meta) = 0;

    // fiCollection::GetCollection(handle) -> read (file_type_id, hash32, hash64).
    virtual bool query_collection_asset(uint32_t handle,
                                        StreamAssetMeta& out_meta) = 0;

    // Calls original strPackfileManager::RegisterStreamingFile(&out_str_index, handle).
    virtual bool call_register_streaming_file(uint32_t handle,
                                              uint32_t& out_str_index) = 0;

    virtual MapTypesRequestResult request_map_types(uint32_t str_index) = 0;

    // GetStreamingModuleByTypeId -> FindSlotFromHashKey -> MakeStrIndex.
    // Returns false if the streaming module for `file_type_id` is not ready yet.
    // Returns true with `out_local_idx == kInvalidLocalSlot` on a miss (new add-on),
    // or with valid `out_local_idx` and `out_str_index` when an existing slot exists.
    virtual bool find_existing_slot(uint32_t file_type_id,
                                    uint32_t hash32,
                                    uint64_t hash64,
                                    uint32_t& out_local_idx,
                                    uint32_t& out_str_index) = 0;

    // strStreamingInfoManager::IsLoaded(str_index).
    virtual bool is_loaded(uint32_t str_index) = 0;

    // The flag SetResourceFlag(str_index) set last: whether the slot's asset is an RSC8 resource.
    virtual bool slot_is_resource(uint32_t str_index) = 0;

    // SetObjectHandle(&str_index, raw_handle) + SetResourceFlag(str_index, is_resource).
    virtual void replace_object_handle(uint32_t str_index,
                                       uint32_t raw_handle,
                                       bool is_resource) = 0;

    // Packfile handle currently bound to a streaming slot. 0 when unknown.
    // Read before ReplaceLate overwrites it.
    virtual uint32_t object_handle(uint32_t /*str_index*/) { return 0u; }

    // Archive external-texture collection for `handle` (TOC 0x97C27D974803FFEC).
    // Null when the asset has no list.
    virtual void* stock_texture_collection(uint32_t /*handle*/) { return nullptr; }

    // Keep that list attached to the streaming slot after a loose-file swap.
    virtual void preserve_stock_texture_list(uint32_t /*str_index*/,
                                             uint32_t /*stock_handle*/,
                                             void* /*collection*/) {}

    // Whether the streaming module for `file_type_id` looks its assets up by hash64
    // (module vtable +0xC8). Returns false while the module is not ready.
    virtual bool module_uses_hash64(uint32_t /*file_type_id*/, bool& out_uses_hash64) {
        out_uses_hash64 = false;
        return false;
    }

    // Makes RawStreamer's GetHash64 answer `key` for `raw_handle`; 0 undoes it.
    virtual bool set_raw_key(uint32_t /*raw_handle*/, uint64_t /*key*/) { return false; }
};

inline constexpr const char* kNoStockNumberReason =
    "no stock asset of this type has this number (a new asset named by its number goes in an addon/ folder)";

enum class NumberedAddonResult : uint8_t {
    Registered,
    NotReady,
    Failed,
};

// Registers a new asset under `key`. RegisterStreamingFile registers a loose file
// under the hash RawStreamer gives it, that of its file name, so the file's handle is
// made to answer `key` first. Whether RegisterStreamingFile asks for the hash there is
// not confirmed, so afterwards the module has to find the new slot under `key`;
// otherwise the file is left as it was registered. The callables are the backend's:
//   uses_hash64(type, bool&) -> bool ready, set_key(raw, key) -> bool,
//   register_file(raw, uint32_t&) -> bool, find(type, key, uint32_t&, uint32_t&) -> bool.
template <typename UsesHash64, typename SetKey, typename RegisterFile, typename FindSlot>
[[nodiscard]] NumberedAddonResult register_numbered_addon(uint32_t file_type_id,
                                                          uint32_t raw_handle,
                                                          uint64_t key,
                                                          uint32_t& out_str_index,
                                                          const char*& out_reason,
                                                          UsesHash64&& uses_hash64,
                                                          SetKey&& set_key,
                                                          RegisterFile&& register_file,
                                                          FindSlot&& find) {
    out_str_index = kInvalidStrIndex;
    out_reason = nullptr;
    bool wide = false;
    if (!uses_hash64(file_type_id, wide)) {
        return NumberedAddonResult::NotReady;
    }
    if (!wide) {
        out_reason = "this type is looked up by a 32-bit hash, so a 64-bit number cannot name a new asset of it";
        return NumberedAddonResult::Failed;
    }
    if (key == 0u || !set_key(raw_handle, key)) {
        out_reason = "RawStreamer's GetHash64 could not be made to answer the number";
        return NumberedAddonResult::Failed;
    }
    uint32_t str_index = kInvalidStrIndex;
    if (!register_file(raw_handle, str_index) || !valid_stream_index(str_index)) {
        (void)set_key(raw_handle, 0u);
        out_reason = "RegisterStreamingFile failed for add-on asset";
        return NumberedAddonResult::Failed;
    }
    out_str_index = str_index;
    uint32_t local_idx = kInvalidLocalSlot;
    uint32_t found = kInvalidStrIndex;
    if (!find(file_type_id, key, local_idx, found) || found != str_index) {
        (void)set_key(raw_handle, 0u);
        out_reason = "the game registered the file, but not under its number (left registered under its file name)";
        return NumberedAddonResult::Failed;
    }
    return NumberedAddonResult::Registered;
}

// Portable Layer 2 router executing the exact boot-interception, add-on registration,
// late-replacement, and IsLoaded safety flow against any `IStreamBackend`.
class StreamRouter {
public:
    StreamRouter(StreamIndex* index,
                 IStreamBackend* backend,
                 StreamLogFn log_fn = nullptr,
                 void* log_user = nullptr) noexcept
        : index_(index), backend_(backend), log_fn_(log_fn), log_user_(log_user) {}

    // Binds all `Pending` entries in `index_` via `backend_->bind_raw_file`.
    std::size_t bind_pending(std::size_t* out_failures = nullptr) {
        if (out_failures != nullptr) {
            *out_failures = 0u;
        }
        if (index_ == nullptr || backend_ == nullptr) {
            return 0u;
        }

        uint64_t gen = 0u;
        const auto snapshot = index_->snapshot_entries(&gen);
        std::size_t bound = 0u;
        std::size_t failed = 0u;

        for (std::size_t i = 0u; i < snapshot.size(); ++i) {
            const auto& entry = snapshot[i];
            if (entry.state != StreamEntryState::Pending) {
                continue;
            }
            if (const char* rejected = preflight_stream_file(entry.local_utf8_path, entry.ext)) {
                index_->mark_entry_state_if_generation(gen, i, StreamEntryState::Failed);
                index_->record_bind_failure();
                ++failed;
                emit_log(StreamEventKind::BindFailed, entry.local_utf8_path.c_str(), rejected);
                continue;
            }
            StreamAssetMeta meta{};
            const uint16_t raw_idx = backend_->bind_raw_file(entry.local_utf8_path.c_str(), meta);
            if (raw_idx == kInvalidRawEntryIndex ||
                meta.file_type_id >= kInvalidFileTypeId ||
                (meta.hash32 == 0u && meta.hash64 == 0u)) {
                index_->mark_entry_state_if_generation(gen, i, StreamEntryState::Failed);
                index_->record_bind_failure();
                ++failed;
                const char* reason = (raw_idx == kInvalidRawEntryIndex)
                                         ? "RawStreamer::GetEntryIndex failed"
                                         : (meta.file_type_id >= kInvalidFileTypeId
                                                ? "unknown streaming file type ID"
                                                : "asset has zero hash32 and hash64");
                emit_log(StreamEventKind::BindFailed,
                         entry.local_utf8_path.c_str(),
                         reason);
                continue;
            }

            if (const char* rejected = resource_bind_error(entry, meta)) {
                index_->mark_entry_state_if_generation(gen, i, StreamEntryState::Failed);
                index_->record_bind_failure();
                ++failed;
                emit_log(StreamEventKind::BindFailed, entry.local_utf8_path.c_str(), rejected);
                continue;
            }

            if (uint64_t number = 0u;
                parse_entry_number_stem(entry.stem, number) && is_mount_only_stream_type(meta.file_type_id)) {
                index_->mark_entry_state_if_generation(gen, i, StreamEntryState::Failed);
                index_->record_bind_failure();
                ++failed;
                emit_log(StreamEventKind::BindFailed,
                         entry.local_utf8_path.c_str(),
                         "maps and bounds are replaced by name only, not by number");
                continue;
            }
            apply_entry_number(entry.stem, meta);
            if (index_->bind_entry_if_generation(
                    gen, i, raw_idx, meta.file_type_id, meta.hash32, meta.hash64, meta.is_resource)) {
                ++bound;
                emit_log(StreamEventKind::Bound,
                         entry.local_utf8_path.c_str(),
                         "bound to RawStreamer collection 0");
            }
        }

        if (out_failures != nullptr) {
            *out_failures = failed;
        }
        return bound;
    }

    // Arms one-shot early registration of `addon/` entries (is_early_addon_path) inside
    // the next on_register_streaming_file call; automatically re-arms while any add-on's
    // streaming module reports not ready.
    void register_addons_at_next_mount() noexcept {
        early_addons_.store(true, std::memory_order_release);
    }

    [[nodiscard]] bool early_addons_armed() const noexcept {
        return early_addons_.load(std::memory_order_acquire);
    }

    // Portable mirror of the 0x0258E220 RegisterStreamingFile detour.
    bool on_register_streaming_file(uint32_t handle, uint32_t& out_str_index) {
        out_str_index = kInvalidStrIndex;
        if (backend_ == nullptr) {
            return false;
        }

        if ((handle >> 16u) != 0u && index_ != nullptr && index_->enabled() &&
            early_addons_.exchange(false, std::memory_order_acq_rel)) {
            const StreamSyncSummary s = sync_pending(true);
            if (s.not_ready > 0u) {
                early_addons_.store(true, std::memory_order_release);
            }
        }

        uint32_t effective_handle = handle;
        bool intercepted = false;
        std::size_t matched_entry_idx = 0u;
        uint64_t matched_gen = 0u;
        uint32_t matched_type_id = kInvalidFileTypeId;
        void* stock_collection = nullptr;
        std::string matched_path;

        if (index_ != nullptr && index_->enabled()) {
            index_->record_register_call();
            if ((handle >> 16u) != 0u && index_->has_bound_entries()) {
                StreamAssetMeta meta{};
                if (backend_->query_collection_asset(handle, meta) &&
                    meta.file_type_id < kInvalidFileTypeId) {
                    uint16_t raw_idx = kInvalidRawEntryIndex;
                    bool raw_resource = false;
                    if (index_->lookup_override(meta.file_type_id, meta.hash32, meta.hash64,
                                                &raw_idx, &matched_entry_idx, &matched_path,
                                                &matched_gen, &raw_resource) &&
                        raw_idx != kInvalidRawEntryIndex) {
                        StreamAssetMeta loose{};
                        if (meta.is_resource && !raw_resource) {
                            index_->mark_entry_state_if_generation(matched_gen, matched_entry_idx, StreamEntryState::Failed);
                            index_->record_bind_failure();
                            emit_log(StreamEventKind::BindFailed, matched_path.c_str(), unreadable_resource_error(matched_path));
                        } else if ((meta.file_type_id != kDrawableType && !is_mount_only_stream_type(meta.file_type_id)) ||
                            (backend_->query_collection_asset(raw_idx, loose) &&
                             matches_map_override(meta, loose))) {
                            effective_handle = raw_idx;
                            matched_type_id = meta.file_type_id;
                            intercepted = true;
                            if (has_stock_texture_list(matched_type_id)) {
                                stock_collection = backend_->stock_texture_collection(handle);
                            }
                        } else {
                            emit_log(StreamEventKind::SyncError, matched_path.c_str(),
                                     "map override requires matching stock hash64 and RSC8 version");
                        }
                    }
                }
            }
        }

        const bool ok = backend_->call_register_streaming_file(effective_handle, out_str_index);
        if (intercepted && index_ != nullptr) {
            if (ok && valid_stream_index(out_str_index)) {
                if (has_stock_texture_list(matched_type_id) && stock_collection != nullptr) {
                    backend_->preserve_stock_texture_list(out_str_index, handle, stock_collection);
                }
                index_->mark_entry_state_if_generation(
                    matched_gen, matched_entry_idx, StreamEntryState::InterceptedAtMount, out_str_index);
                index_->record_mount_intercept();
                emit_log(StreamEventKind::InterceptedAtMount,
                         matched_path.c_str(),
                         "swapped packfile handle to RawStreamer collection 0 at mount");
            } else {
                index_->mark_entry_state_if_generation(
                    matched_gen, matched_entry_idx, StreamEntryState::Failed);
                emit_log(StreamEventKind::SyncError,
                         matched_path.c_str(),
                         "RegisterStreamingFile failed for mount-intercepted override");
            }
        }
        return ok;
    }

    // Binds any Pending entries and reconciles BoundToRaw entries on the main/mount thread.
    // When `early_addons_only` is true, only `addon/` entries that resolve to brand-new
    // add-ons are registered, leaving stock-slot replacements to mount intercept / tick sync.
    StreamSyncSummary sync_pending(bool early_addons_only = false) {
        StreamSyncSummary summary{};
        if (index_ == nullptr || backend_ == nullptr || !index_->enabled()) {
            return summary;
        }

        const auto sync = index_->try_sync();
        if (!sync) {
            summary.contended = true;
            summary.not_ready = early_addons_only ? 1u : 0u;
            return summary;
        }

        if (!early_addons_only || !early_addon_retry_.prepared(*index_)) {
            summary.bound_now = bind_pending(&summary.failures);
        }

        const auto reconcile = [&](uint64_t gen, std::size_t i, const StreamEntry& entry) {

            if (entry.state != StreamEntryState::BoundToRaw ||
                entry.raw_entry_idx == kInvalidRawEntryIndex ||
                entry.file_type_id >= kInvalidFileTypeId ||
                is_mount_only_stream_type(entry.file_type_id)) {
                return false;
            }
            uint32_t local_idx = kInvalidLocalSlot;
            uint32_t str_index = kInvalidStrIndex;
            if (!backend_->find_existing_slot(
                    entry.file_type_id, entry.hash32, entry.hash64, local_idx, str_index)) {
                // Streaming module not initialized yet; keep BoundToRaw for a later retry.
                ++summary.not_ready;
                return true;
            }

            const bool loaded = (local_idx != kInvalidLocalSlot && str_index != kInvalidStrIndex)
                                    ? backend_->is_loaded(str_index)
                                    : false;
            const StreamSyncPlan plan = plan_stream_sync(local_idx, str_index, loaded);
            if (early_addons_only && plan.action != StreamSyncAction::RegisterAddon) {
                return false;
            }

            if (uint64_t number = 0u; plan.action == StreamSyncAction::RegisterAddon &&
                                      parse_entry_number_stem(entry.stem, number)) {
                if (early_addons_only) {
                    return false;
                }
                if (!is_early_addon_path(entry.local_utf8_path)) {
                    index_->mark_entry_state_if_generation(gen, i, StreamEntryState::Failed);
                    ++summary.failures;
                    emit_log(StreamEventKind::SyncError, entry.local_utf8_path.c_str(),
                             kNoStockNumberReason);
                    return true;
                }
                uint32_t new_str_index = kInvalidStrIndex;
                const char* reason = nullptr;
                const auto result = register_numbered_addon(
                    entry.file_type_id, static_cast<uint32_t>(entry.raw_entry_idx), number,
                    new_str_index, reason,
                    [&](uint32_t type, bool& wide) { return backend_->module_uses_hash64(type, wide); },
                    [&](uint32_t raw, uint64_t key) { return backend_->set_raw_key(raw, key); },
                    [&](uint32_t raw, uint32_t& out) { return backend_->call_register_streaming_file(raw, out); },
                    [&](uint32_t type, uint64_t key, uint32_t& local, uint32_t& found) {
                        return backend_->find_existing_slot(type, 0u, key, local, found);
                    });
                if (result == NumberedAddonResult::NotReady) {
                    ++summary.not_ready;
                    return true;
                }
                if (result == NumberedAddonResult::Failed) {
                    index_->mark_entry_state_if_generation(gen, i, StreamEntryState::Failed);
                    ++summary.failures;
                    emit_log(StreamEventKind::SyncError, entry.local_utf8_path.c_str(), reason);
                    return false;
                }
                index_->mark_entry_state_if_generation(
                    gen, i, StreamEntryState::RegisteredAddon, new_str_index);
                index_->record_addon_registered();
                ++summary.addons_registered;
                emit_log(StreamEventKind::RegisteredAddon, entry.local_utf8_path.c_str(),
                         "registered brand-new add-on streaming asset under its number");
                return false;
            }

            if (plan.action == StreamSyncAction::RegisterAddon) {
                uint32_t new_str_index = kInvalidStrIndex;
                if (backend_->call_register_streaming_file(
                        static_cast<uint32_t>(entry.raw_entry_idx), new_str_index) &&
                    valid_stream_index(new_str_index)) {
                    index_->mark_entry_state_if_generation(
                        gen, i, StreamEntryState::RegisteredAddon, new_str_index);
                    index_->record_addon_registered();
                    ++summary.addons_registered;
                    emit_log(StreamEventKind::RegisteredAddon,
                             entry.local_utf8_path.c_str(),
                             "registered brand-new add-on streaming asset");
                } else {
                    index_->mark_entry_state_if_generation(gen, i, StreamEntryState::Failed);
                    ++summary.failures;
                    emit_log(StreamEventKind::SyncError,
                             entry.local_utf8_path.c_str(),
                             "RegisterStreamingFile failed for add-on asset");
                }
            } else if (plan.action == StreamSyncAction::ReplaceLate && !entry.is_resource &&
                       backend_->slot_is_resource(plan.str_index)) {
                index_->mark_entry_state_if_generation(gen, i, StreamEntryState::Failed);
                index_->record_bind_failure();
                ++summary.failures;
                emit_log(StreamEventKind::BindFailed, entry.local_utf8_path.c_str(),
                         unreadable_resource_error(entry.local_utf8_path));
            } else if (plan.action == StreamSyncAction::ReplaceLate) {
                void* stock_collection = nullptr;
                uint32_t stock_handle = 0u;
                if (has_stock_texture_list(entry.file_type_id)) {
                    stock_handle = backend_->object_handle(plan.str_index);
                    if ((stock_handle >> 16u) != 0u) {
                        stock_collection = backend_->stock_texture_collection(stock_handle);
                    }
                }
                backend_->replace_object_handle(
                    plan.str_index,
                    static_cast<uint32_t>(entry.raw_entry_idx),
                    entry.is_resource);
                if (stock_collection != nullptr) {
                    backend_->preserve_stock_texture_list(plan.str_index, stock_handle, stock_collection);
                }
                index_->mark_entry_state_if_generation(
                    gen, i, StreamEntryState::ReplacedLate, plan.str_index);
                index_->record_late_replacement();
                ++summary.late_replacements;
                emit_log(StreamEventKind::ReplacedLate,
                         entry.local_utf8_path.c_str(),
                         "rebound unloaded streaming slot to RawStreamer handle");
            } else if (plan.action == StreamSyncAction::SkipLoaded) {
                index_->mark_entry_state_if_generation(
                    gen, i, StreamEntryState::SkippedLoaded, plan.str_index);
                index_->record_skipped_loaded();
                ++summary.skipped_loaded;
                emit_log(StreamEventKind::SkippedLoaded,
                         entry.local_utf8_path.c_str(),
                         "asset already loaded in streaming memory; skipped safely");
            }
            return false;
        };
        if (early_addons_only) {
            early_addon_retry_.reconcile(*index_, reconcile);
        } else {
            uint64_t gen = 0u;
            const auto snapshot = index_->snapshot_entries(&gen);
            for (std::size_t i = 0u; i < snapshot.size(); ++i) {
                reconcile(gen, i, snapshot[i]);
            }
            request_registered_map_types(*index_, summary,
                [&](uint32_t str_index) { return backend_->request_map_types(str_index); },
                [&](StreamEventKind kind, const char* path, const char* detail) {
                    emit_log(kind, path, detail);
                });
        }
        return summary;
    }

private:
    void emit_log(StreamEventKind kind, const char* path, const char* detail) const noexcept {
        if (log_fn_ != nullptr) {
            try {
                log_fn_(kind, path, detail, log_user_);
            } catch (...) {
            }
        }
    }

    StreamIndex* index_ = nullptr;
    IStreamBackend* backend_ = nullptr;
    StreamLogFn log_fn_ = nullptr;
    void* log_user_ = nullptr;
    std::atomic<bool> early_addons_{false};
    EarlyAddonRetry early_addon_retry_{};
};

} // namespace vise_vfs
