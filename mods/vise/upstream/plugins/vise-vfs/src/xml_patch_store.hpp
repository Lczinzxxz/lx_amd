#pragma once

// Portable discovery, cache naming, and atomic materialization for vise.xml_patch.v1.
// No Win32 headers. Safe to include from Linux CI tests and the Win64 hook.

#include "psin_transcoder.hpp"
#include "xml_patch_engine.hpp"
#include "xml_preset_registry.hpp"
#if !defined(_WIN32) || defined(PENGVIN_NATIVE)
#include "vfs_platform.hpp"
#endif

#include <algorithm>
#include <array>
#include <atomic>
#include <cstdint>
#include <cstdio>
#include <filesystem>
#include <fstream>
#include <map>
#include <memory>
#include <mutex>
#include <shared_mutex>
#include <string>
#include <string_view>
#include <unordered_map>
#include <unordered_set>
#include <utility>
#include <vector>

namespace vise_vfs {

inline constexpr std::size_t kMaxPatchFileBytes = 1024u * 1024u;
inline constexpr std::size_t kMaxXmlBytes = xml_patch::kMaxDocumentBytes;

using PresetRoot = xml_presets::PresetRoot;

using PatchLogFn = void (*)(void* user, bool warning, const char* line);

enum class PatchPublishStatus : std::uint8_t {
    Published = 0,
    BinarySkip,
    Failed,
    NoPatches,
    Superseded,
};

struct PatchPublishResult {
    PatchPublishStatus status = PatchPublishStatus::Failed;
    std::string cache_utf8;
    std::string diagnostic;
    xml_patch::ApplyReport report;
};

struct PatchScanStats {
    std::size_t files_seen = 0u;
    std::size_t files_ok = 0u;
    std::size_t targets = 0u;
    std::size_t warnings = 0u;
    std::size_t errors = 0u;
    std::size_t skipped = 0u;
    std::vector<std::string> messages;
};

enum class PatchTargetAction : std::uint8_t { None = 0, Materialize, ForceStock };

[[nodiscard]] inline std::string format_patch_conflict_summary(const xml_patch::ApplyReport& report) {
    return xml_patch::format_report_summary(report);
}

[[nodiscard]] inline std::string format_xml_patch_menu_status(bool enabled,
                                                              std::size_t files,
                                                              std::size_t targets,
                                                              std::size_t warnings) {
    char buf[96]{};
    if (!enabled) {
        std::snprintf(buf, sizeof(buf), "XML patches: OFF");
    } else if (warnings > 0u) {
        std::snprintf(buf, sizeof(buf), "XML patches: %zu file(s), %zu target(s), %zu warn",
                      files, targets, warnings);
    } else {
        std::snprintf(buf, sizeof(buf), "XML patches: %zu file(s), %zu target(s)", files, targets);
    }
    return std::string(buf);
}

namespace patch_store_detail {

inline constexpr std::uint64_t kFnvOffset = 14695981039346656037ull;
inline constexpr std::uint64_t kFnvPrime = 1099511628211ull;

[[nodiscard]] inline char ascii_lower(char ch) noexcept {
    return (ch >= 'A' && ch <= 'Z') ? static_cast<char>(ch + ('a' - 'A')) : ch;
}

[[nodiscard]] inline std::string ascii_lower_copy(std::string_view text) {
    std::string out;
    out.resize(text.size());
    for (std::size_t i = 0u; i < text.size(); ++i) {
        out[i] = ascii_lower(text[i]);
    }
    return out;
}

[[nodiscard]] inline std::string path_to_utf8(const std::filesystem::path& path) {
    const auto u8 = path.u8string();
    return std::string(reinterpret_cast<const char*>(u8.data()), u8.size());
}

[[nodiscard]] inline std::string path_to_generic_utf8(const std::filesystem::path& path) {
    const auto u8 = path.generic_u8string();
    return std::string(reinterpret_cast<const char*>(u8.data()), u8.size());
}

[[nodiscard]] inline std::string normalize_prefix(std::string_view prefix) {
    std::string out;
    out.reserve(prefix.size());
    for (const char ch : prefix) {
        out.push_back(ch == '\\' ? '/' : ch);
    }
    while (!out.empty() && out.front() == '/') {
        out.erase(out.begin());
    }
    while (!out.empty() && out.back() == '/') {
        out.pop_back();
    }
    return out;
}

[[nodiscard]] inline bool contains_control(std::string_view text) noexcept {
    for (const char ch : text) {
        const auto c = static_cast<unsigned char>(ch);
        if (c < 0x20u || c == 0x7Fu) {
            return true;
        }
    }
    return false;
}

[[nodiscard]] inline bool has_dotdot(std::string_view text) noexcept {
    std::size_t pos = 0u;
    while (pos < text.size()) {
        const std::size_t sep = text.find_first_of("/\\", pos);
        const std::size_t end = (sep == std::string_view::npos) ? text.size() : sep;
        if (text.substr(pos, end - pos) == "..") {
            return true;
        }
        if (sep == std::string_view::npos) {
            break;
        }
        pos = sep + 1u;
    }
    return false;
}

[[nodiscard]] inline bool within_root(const std::filesystem::path& candidate,
                                      const std::filesystem::path& root) {
    if (root.empty()) {
        return false;
    }
    std::error_code ec;
    const std::filesystem::path canon = std::filesystem::weakly_canonical(candidate, ec);
    if (ec) {
        return false;
    }
    auto root_it = root.begin();
    auto root_end = root.end();
    if (root_it != root_end) {
        auto last = root_end;
        --last;
        if (last != root_it && last->empty()) {
            root_end = last;
        }
    }
    auto cand_it = canon.begin();
    for (; root_it != root_end; ++root_it, ++cand_it) {
        if (cand_it == canon.end() || *cand_it != *root_it) {
            return false;
        }
    }
    return true;
}

[[nodiscard]] inline std::uint64_t fnv1a(std::string_view bytes, std::uint64_t hash = kFnvOffset) noexcept {
    for (const char ch : bytes) {
        hash ^= static_cast<std::uint64_t>(static_cast<unsigned char>(ch));
        hash *= kFnvPrime;
    }
    return hash;
}

[[nodiscard]] inline std::string hex16(std::uint64_t value) {
    static constexpr char kDigits[] = "0123456789abcdef";
    std::string out(16u, '0');
    for (std::size_t i = 0u; i < 16u; ++i) {
        const std::size_t shift = (15u - i) * 4u;
        out[i] = kDigits[(value >> shift) & 0xFull];
    }
    return out;
}

// Top-level "enabled": false drops the file. Missing or any other value keeps it.
// A scanner failure keeps the file so the real parser can report the error.
[[nodiscard]] inline bool top_level_enabled(std::string_view json) noexcept {
    std::size_t i = 0u;
    while (i < json.size() && (json[i] == ' ' || json[i] == '\t' || json[i] == '\n' || json[i] == '\r')) {
        ++i;
    }
    if (i >= json.size() || json[i] != '{') {
        return true;
    }
    ++i;
    while (i < json.size()) {
        while (i < json.size() && (json[i] == ' ' || json[i] == '\t' || json[i] == '\n' || json[i] == '\r' ||
                                   json[i] == ',')) {
            ++i;
        }
        if (i < json.size() && json[i] == '}') {
            return true;
        }
        if (i >= json.size() || json[i] != '"') {
            return true;
        }
        ++i;
        std::string key;
        while (i < json.size()) {
            const char ch = json[i++];
            if (ch == '\\') {
                if (i >= json.size()) {
                    return true;
                }
                key.push_back(json[i++]);
                continue;
            }
            if (ch == '"') {
                break;
            }
            if (static_cast<unsigned char>(ch) < 0x20u) {
                return true;
            }
            key.push_back(ch);
        }
        while (i < json.size() && (json[i] == ' ' || json[i] == '\t' || json[i] == '\n' || json[i] == '\r')) {
            ++i;
        }
        if (i >= json.size() || json[i] != ':') {
            return true;
        }
        ++i;
        while (i < json.size() && (json[i] == ' ' || json[i] == '\t' || json[i] == '\n' || json[i] == '\r')) {
            ++i;
        }
        if (i >= json.size()) {
            return true;
        }
        const bool is_enabled = (key == "enabled");
        const char c = json[i];
        if (c == '"') {
            ++i;
            while (i < json.size()) {
                if (json[i] == '\\') {
                    i += (i + 1u < json.size()) ? 2u : 1u;
                    continue;
                }
                if (json[i] == '"') {
                    ++i;
                    break;
                }
                ++i;
            }
            continue;
        }
        if (c == '{' || c == '[') {
            const char open = c;
            const char close = (c == '{') ? '}' : ']';
            int depth = 0;
            bool in_str = false;
            for (; i < json.size(); ++i) {
                const char ch = json[i];
                if (in_str) {
                    if (ch == '\\') {
                        ++i;
                        continue;
                    }
                    if (ch == '"') {
                        in_str = false;
                    }
                    continue;
                }
                if (ch == '"') {
                    in_str = true;
                } else if (ch == open) {
                    ++depth;
                } else if (ch == close) {
                    --depth;
                    if (depth == 0) {
                        ++i;
                        break;
                    }
                }
            }
            (void)is_enabled;
            continue;
        }
        const std::size_t start = i;
        while (i < json.size() && json[i] != ',' && json[i] != '}' && json[i] != ' ' && json[i] != '\n' &&
               json[i] != '\r' && json[i] != '\t') {
            ++i;
        }
        if (is_enabled) {
            const std::string_view word = json.substr(start, i - start);
            if (word == "false") {
                return false;
            }
            return true;
        }
    }
    return true;
}

enum class BinaryKind : std::uint8_t { Text = 0, Rsc8, Rbf0, Psin, PsinSwapped, Nul, Binary };

[[nodiscard]] inline BinaryKind classify_base(std::string_view bytes) noexcept {
    std::string_view view = bytes;
    if (view.size() >= 3u && static_cast<unsigned char>(view[0]) == 0xEFu &&
        static_cast<unsigned char>(view[1]) == 0xBBu && static_cast<unsigned char>(view[2]) == 0xBFu) {
        view.remove_prefix(3u);
    }
    // Stock PSIN payloads carry interior NUL bytes inside the first 64 bytes
    // (chunk lengths, hashes, padding). Those still have to reach the transcoder.
    if (view.size() >= 4u && view[0] == 'P' && view[1] == 'S' && view[2] == 'I' && view[3] == 'N') {
        return BinaryKind::Psin;
    }
    if (view.size() >= 4u && static_cast<unsigned char>(view[0]) == 0x4Eu &&
        static_cast<unsigned char>(view[1]) == 0x49u && static_cast<unsigned char>(view[2]) == 0x53u &&
        static_cast<unsigned char>(view[3]) == 0x50u) {
        return BinaryKind::PsinSwapped;
    }
    const std::size_t probe = std::min<std::size_t>(bytes.size(), 64u);
    for (std::size_t i = 0u; i < probe; ++i) {
        if (bytes[i] == '\0') {
            return BinaryKind::Nul;
        }
    }
    std::size_t skipped = 0u;
    while (!view.empty() && skipped < 64u) {
        const unsigned char c = static_cast<unsigned char>(view.front());
        if (c != ' ' && c != '\t' && c != '\r' && c != '\n') {
            break;
        }
        view.remove_prefix(1u);
        ++skipped;
    }
    auto starts = [&](std::string_view magic) noexcept {
        return view.size() >= magic.size() && view.substr(0u, magic.size()) == magic;
    };
    if (starts("RSC8")) {
        return BinaryKind::Rsc8;
    }
    if (starts("RBF0")) {
        return BinaryKind::Rbf0;
    }
    if (starts("<?xml") || starts("<")) {
        return BinaryKind::Text;
    }
    return BinaryKind::Binary;
}

[[nodiscard]] inline const char* binary_name(BinaryKind kind) noexcept {
    switch (kind) {
        case BinaryKind::Rsc8: return "RSC8";
        case BinaryKind::Rbf0: return "RBF0";
        case BinaryKind::Psin: return "PSIN";
        case BinaryKind::PsinSwapped: return "PSIN-swapped";
        case BinaryKind::Nul: return "NUL";
        case BinaryKind::Binary: return "binary";
        case BinaryKind::Text: return "text";
    }
    return "binary";
}

} // namespace patch_store_detail

class XmlPatchStore {
public:
    void set_log(PatchLogFn fn, void* user) noexcept {
        std::lock_guard lock(log_mu_);
        log_fn_ = fn;
        log_user_ = user;
    }

    void set_log_conflicts(bool enabled) noexcept {
        log_conflicts_.store(enabled, std::memory_order_relaxed);
    }

    [[nodiscard]] bool log_conflicts() const noexcept {
        return log_conflicts_.load(std::memory_order_relaxed);
    }

    void clear() {
        std::unique_lock lock(mu_);
        by_target_.clear();
        raw_by_target_.clear();
        settled_.clear();
        stock_forced_.clear();
        has_patches_.store(false, std::memory_order_release);
        generation_.fetch_add(1u, std::memory_order_acq_rel);
        stats_ = PatchScanStats{};
        {
            std::lock_guard gates(gates_mu_);
            gates_.clear();
        }
    }

    [[nodiscard]] PatchScanStats scan(const std::filesystem::path& mods_root,
                                      const std::vector<xml_presets::PresetRoot>& extra_roots = {}) {
        PatchScanStats stats{};
        struct StoredPatch {
            xml_patch::PatchDocument doc;
            std::string raw;
        };
        std::map<std::string, std::vector<StoredPatch>> grouped;

        std::error_code ec;
        const std::filesystem::path root = std::filesystem::weakly_canonical(mods_root, ec);
        const std::filesystem::path scan_root = ec ? mods_root : root;
        ec.clear();

        xml_presets::PresetRegistry presets;
        const bool presets_ready = presets.scan(scan_root, extra_roots);

        std::vector<std::pair<std::string, std::filesystem::path>> found;
        const bool mods_is_dir = std::filesystem::is_directory(scan_root, ec) && !ec &&
                                 !(std::filesystem::is_symlink(mods_root, ec) && !ec);
        if (mods_is_dir) {
            collect_tree(scan_root, scan_root / "patches", {}, found, stats);
            ec.clear();
            std::filesystem::directory_iterator top(scan_root, std::filesystem::directory_options::skip_permission_denied, ec);
            const std::filesystem::directory_iterator end{};
            for (; !ec && top != end; top.increment(ec)) {
                const std::filesystem::directory_entry& entry = *top;
                std::error_code entry_ec;
                if (entry.is_symlink(entry_ec) || entry_ec || !entry.is_directory(entry_ec) || entry_ec) {
                    continue;
                }
                const std::string name = patch_store_detail::ascii_lower_copy(
                    patch_store_detail::path_to_utf8(entry.path().filename()));
                if (name.empty() || name.front() == '.' || name == "patches" || name == "stream" ||
                    name == "textures") {
                    continue;
                }
                collect_tree(scan_root, entry.path() / "patches", {}, found, stats);
            }
        }

        for (const xml_presets::PresetRoot& extra : extra_roots) {
            if (extra.dir.empty()) {
                continue;
            }
            std::error_code extra_ec;
            if (std::filesystem::is_symlink(extra.dir, extra_ec) && !extra_ec) {
                ++stats.skipped;
                continue;
            }
            extra_ec.clear();
            if (!std::filesystem::is_directory(extra.dir, extra_ec) || extra_ec) {
                continue;
            }
            const std::filesystem::path canon_extra = std::filesystem::weakly_canonical(extra.dir, extra_ec);
            const std::filesystem::path extra_root = extra_ec ? extra.dir : canon_extra;
            const std::string norm_prefix = patch_store_detail::normalize_prefix(extra.prefix);
            if (!norm_prefix.empty() &&
                (patch_store_detail::contains_control(norm_prefix) ||
                 patch_store_detail::has_dotdot(norm_prefix))) {
                ++stats.skipped;
                ++stats.warnings;
                push_message(stats, "rejected extra patch root prefix");
                continue;
            }
            collect_tree(extra_root, extra_root, norm_prefix, found, stats);
        }

        if (!found.empty()) {
            std::sort(found.begin(), found.end(), [](const auto& a, const auto& b) { return a.first < b.first; });
            found.erase(std::unique(found.begin(), found.end(),
                                    [](const auto& a, const auto& b) { return a.first == b.first; }),
                        found.end());

            for (const auto& item : found) {
                ++stats.files_seen;
                if (presets_ready && !presets.is_patch_file_enabled(item.first)) {
                    ++stats.skipped;
                    continue;
                }
                std::string error;
                std::string raw;
                xml_patch::PatchDocument doc;
                if (!load_one(scan_root, item.second, item.first, doc, raw, error)) {
                    if (error == "disabled") {
                        ++stats.skipped;
                        continue;
                    }
                    ++stats.errors;
                    push_message(stats, error.empty() ? (item.first + ": rejected") : error);
                    continue;
                }
                ++stats.files_ok;
                const std::string target = doc.target;
                grouped[target].push_back(StoredPatch{std::move(doc), std::move(raw)});
            }
            std::map<std::string, std::vector<xml_patch::PatchDocument>> docs_only;
            std::map<std::string, std::vector<std::string>> raws_only;
            for (auto& entry : grouped) {
                std::vector<xml_patch::PatchDocument> order;
                order.reserve(entry.second.size());
                for (const StoredPatch& stored : entry.second) {
                    order.push_back(stored.doc);
                }
                xml_patch::sort_patches(order);
                std::vector<StoredPatch> sorted;
                sorted.reserve(entry.second.size());
                for (const xml_patch::PatchDocument& doc : order) {
                    for (StoredPatch& stored : entry.second) {
                        if (stored.doc.source_path == doc.source_path && stored.doc.mod == doc.mod &&
                            stored.doc.priority == doc.priority) {
                            sorted.push_back(std::move(stored));
                            break;
                        }
                    }
                }
                std::vector<std::string> raw_sorted;
                raw_sorted.reserve(sorted.size());
                for (StoredPatch& stored : sorted) {
                    raw_sorted.push_back(std::move(stored.raw));
                    docs_only[entry.first].push_back(std::move(stored.doc));
                }
                raws_only.emplace(entry.first, std::move(raw_sorted));
            }
            stats.targets = docs_only.size();
            publish_scan(scan_root, stats, std::move(docs_only), std::move(raws_only));
        } else {
            publish_scan(scan_root, stats, {}, {});
        }
        return stats;
    }

    [[nodiscard]] bool has_patches() const noexcept {
        return has_patches_.load(std::memory_order_acquire);
    }

    [[nodiscard]] std::uint64_t generation() const noexcept {
        return generation_.load(std::memory_order_acquire);
    }

    [[nodiscard]] PatchScanStats stats() const {
        std::shared_lock lock(mu_);
        return stats_;
    }

    [[nodiscard]] std::filesystem::path mods_root() const {
        std::shared_lock lock(mu_);
        return mods_root_;
    }

    [[nodiscard]] PatchTargetAction action_for(std::string_view vfs_path) const {
        if (!has_patches_.load(std::memory_order_acquire)) {
            return PatchTargetAction::None;
        }
        std::string key;
        if (!normalize_vfs_path(vfs_path, key)) {
            return PatchTargetAction::None;
        }
        std::shared_lock lock(mu_);
        if (stock_forced_.find(key) != stock_forced_.end()) {
            return PatchTargetAction::ForceStock;
        }
        if (by_target_.find(key) == by_target_.end() || settled_.find(key) != settled_.end()) {
            return PatchTargetAction::None;
        }
        return PatchTargetAction::Materialize;
    }

    [[nodiscard]] bool has_pending_target(std::string_view vfs_path) const {
        return action_for(vfs_path) == PatchTargetAction::Materialize;
    }

    void note_give_up(std::string_view vfs_path, std::string_view diagnostic) {
        std::string key;
        if (!normalize_vfs_path(vfs_path, key)) {
            return;
        }
        const std::uint64_t gen = generation();
        if (remember(key, gen, true) && !diagnostic.empty()) {
            log_line(true, std::string(diagnostic));
        }
    }

    [[nodiscard]] std::shared_ptr<std::mutex> materialize_mutex(std::string_view vfs_path) {
        std::string key;
        if (!normalize_vfs_path(vfs_path, key)) {
            key.assign(vfs_path);
        }
        std::lock_guard lock(gates_mu_);
        std::shared_ptr<std::mutex>& slot = gates_[key];
        if (!slot) {
            slot = std::make_shared<std::mutex>();
        }
        return slot;
    }

    [[nodiscard]] bool copy_patches(std::string_view vfs_path,
                                   std::vector<xml_patch::PatchDocument>& docs,
                                   std::vector<std::string>& raws,
                                   std::uint64_t& out_generation) const {
        docs.clear();
        raws.clear();
        std::string key;
        if (!normalize_vfs_path(vfs_path, key)) {
            return false;
        }
        std::shared_lock lock(mu_);
        const auto it = by_target_.find(key);
        if (it == by_target_.end()) {
            return false;
        }
        docs = it->second;
        const auto raw_it = raw_by_target_.find(key);
        if (raw_it != raw_by_target_.end()) {
            raws = raw_it->second;
        }
        out_generation = generation_.load(std::memory_order_relaxed);
        return !docs.empty();
    }

    [[nodiscard]] static std::uint64_t cache_hash(std::string_view canonical_key,
                                                  const std::vector<std::string>& raw_in_apply_order) noexcept {
        std::uint64_t hash = patch_store_detail::fnv1a(canonical_key);
        for (const std::string& raw : raw_in_apply_order) {
            hash = patch_store_detail::fnv1a(raw, hash);
            hash = patch_store_detail::fnv1a(std::string_view("\n", 1u), hash);
        }
        return hash;
    }

    [[nodiscard]] static std::string cache_file_name(std::uint64_t hash) {
        return patch_store_detail::hex16(hash) + ".meta";
    }

    [[nodiscard]] static bool utf8_path_fits(std::string_view utf8_path) noexcept {
        return !utf8_path.empty() && utf8_path.size() <= kRageLocalMaxPathBytes &&
               !patch_store_detail::contains_control(utf8_path) && !patch_store_detail::has_dotdot(utf8_path);
    }

    [[nodiscard]] static bool base_is_text(std::string_view bytes) noexcept {
        return patch_store_detail::classify_base(bytes) == patch_store_detail::BinaryKind::Text;
    }

    [[nodiscard]] static const char* base_binary_name(std::string_view bytes) noexcept {
        return patch_store_detail::binary_name(patch_store_detail::classify_base(bytes));
    }

    // Writes `<mods>/.vise_cache/<16 hex>.meta` via a sibling `.tmp`, then renames.
    // Does not touch VfsIndex. On failure the temp file is removed and nothing is published.
    [[nodiscard]] PatchPublishResult publish_merged(const std::filesystem::path& mods_root,
                                                    VfsIndex& index,
                                                    std::string_view vfs_path,
                                                    std::string_view base_bytes,
                                                    std::string_view base_label) {
        PatchPublishResult result;
        std::string key;
        if (!normalize_vfs_path(vfs_path, key)) {
            result.diagnostic = "[vise-vfs] xml patch skipped: virtual path rejected";
            log_line(true, result.diagnostic);
            return result;
        }

        std::vector<xml_patch::PatchDocument> docs;
        std::vector<std::string> raws;
        std::uint64_t gen = 0u;
        if (!copy_patches(key, docs, raws, gen)) {
            result.status = PatchPublishStatus::NoPatches;
            return result;
        }
        if (raws.size() != docs.size()) {
            raws.resize(docs.size());
        }

        const patch_store_detail::BinaryKind kind = patch_store_detail::classify_base(base_bytes);
        auto skip_binary = [&]() {
            result.status = PatchPublishStatus::BinarySkip;
            result.diagnostic = "[vise-vfs] xml patch skipped " + key +
                                ": target is binary PSO/RBF/RSC8; skipping text XML patch until binary PSO "
                                "patching is enabled (" +
                                patch_store_detail::binary_name(kind) + ")";
            remember(key, gen, true);
            log_line(true, result.diagnostic);
        };

        std::string transcoded_xml;
        std::string effective_label(base_label);
        std::string_view xml_bytes = base_bytes;
        if (kind == patch_store_detail::BinaryKind::Psin) {
            vise_vfs::psin::TranscodeResult transcoded;
            const bool decoded = vise_vfs::psin::transcode_psin_to_xml(base_bytes, nullptr, transcoded);
            if (!decoded || !transcoded.ok || transcoded.xml.empty()) {
                skip_binary();
                return result;
            }
            transcoded_xml = std::move(transcoded.xml);
            xml_bytes = transcoded_xml;
            effective_label += "+psin";
        } else if (kind != patch_store_detail::BinaryKind::Text) {
            skip_binary();
            return result;
        }
        if (xml_bytes.size() > kMaxXmlBytes) {
            result.diagnostic = "[vise-vfs] xml patch skipped " + key + ": base exceeds 16 MiB";
            remember(key, gen, true);
            log_line(true, result.diagnostic);
            return result;
        }

        const xml_patch::ApplyResult applied = xml_patch::apply_patches(xml_bytes, docs);
        result.report = applied.report;
        // A managed vehicle catalogue cannot use a partial set of declarations.
        // Leave the upstream best-effort policy intact for unrelated documents.
        const bool required = std::any_of(docs.begin(), docs.end(),
            [](const auto& doc) { return doc.mod == "vehicle-forge"; });
        const auto& report = applied.report;
        const bool incomplete = report.applied_ops == 0 || !report.errors.empty() ||
            !report.missing_targets.empty() || !report.conflicts.empty() || report.skipped_ops != 0;
        if (!applied.ok || (required && incomplete)) {
            result.diagnostic = "[vise-vfs] xml patch failed " + key + " base=" + effective_label + " " +
                                format_patch_conflict_summary(applied.report);
            remember(key, gen, true);
            log_line(true, result.diagnostic);
            return result;
        }

        const std::uint64_t hash = cache_hash(key, raws);
        const std::string leaf = cache_file_name(hash);
        const std::filesystem::path cache_dir = mods_root / ".vise_cache";
        const std::filesystem::path final_path = cache_dir / leaf;
        const std::filesystem::path temp_path = cache_dir / (leaf + ".tmp");
        const std::string final_utf8 = patch_store_detail::path_to_utf8(final_path);
        std::string title_utf8 = final_utf8;
#if !defined(_WIN32) || defined(PENGVIN_NATIVE)
        // PengVIn: fiDeviceLocal opens the cached file by the path the title sees it at.
        if (!platform::to_title_path(title_utf8)) {
            result.diagnostic = "[vise-vfs] xml patch failed " + key + ": cache path rejected by title mapping";
            remember(key, gen, true);
            log_line(true, result.diagnostic);
            return result;
        }
#endif
        if (!utf8_path_fits(title_utf8)) {
            result.diagnostic = "[vise-vfs] skipped 1 file(s) exceeding RAGE local path limit (250 bytes)";
            remember(key, gen, true);
            log_line(true, result.diagnostic);
            return result;
        }

        std::error_code ec;
        if (std::filesystem::is_symlink(mods_root, ec) && !ec) {
            result.diagnostic = "[vise-vfs] xml patch failed " + key + ": cache root symlink rejected";
            remember(key, gen, true);
            log_line(true, result.diagnostic);
            return result;
        }
        ec.clear();
        std::filesystem::create_directories(cache_dir, ec);
        if (ec) {
            result.diagnostic = "[vise-vfs] xml patch failed " + key + ": cache directory";
            remember(key, gen, true);
            log_line(true, result.diagnostic);
            return result;
        }

        bool reused = false;
        if (std::filesystem::is_regular_file(final_path, ec) && !ec) {
            const auto existing = std::filesystem::file_size(final_path, ec);
            // The key identifies a target and edits, not the current stock bytes.
            if (!ec && existing == applied.xml.size()) {
                std::ifstream cached(final_path, std::ios::binary);
                std::array<char, 8192> chunk{};
                std::string_view remaining(applied.xml);
                while (cached && !remaining.empty()) {
                    const auto n = (std::min)(remaining.size(), chunk.size());
                    if (!cached.read(chunk.data(), static_cast<std::streamsize>(n)) ||
                        remaining.substr(0, n) != std::string_view(chunk.data(), n)) break;
                    remaining.remove_prefix(n);
                }
                reused = remaining.empty() && cached.peek() == std::char_traits<char>::eof() &&
                         cached.eof() && !cached.bad();
            }
        }
        ec.clear();
        if (!reused) {
            {
                std::ofstream out(temp_path, std::ios::binary | std::ios::trunc);
                if (!out.is_open()) {
                    result.diagnostic = "[vise-vfs] xml patch failed " + key + ": cache temp open";
                    remember(key, gen, true);
                    log_line(true, result.diagnostic);
                    return result;
                }
                out.write(applied.xml.data(), static_cast<std::streamsize>(applied.xml.size()));
                out.flush();
                if (!out.good()) {
                    out.close();
                    (void)std::filesystem::remove(temp_path, ec);
                    result.diagnostic = "[vise-vfs] xml patch failed " + key + ": cache temp write";
                    remember(key, gen, true);
                    log_line(true, result.diagnostic);
                    return result;
                }
            }
            std::filesystem::rename(temp_path, final_path, ec);
            if (ec) {
                std::error_code remove_ec;
                (void)std::filesystem::remove(final_path, remove_ec);
                ec.clear();
                std::filesystem::rename(temp_path, final_path, ec);
            }
            if (ec) {
                (void)std::filesystem::remove(temp_path, ec);
                result.diagnostic = "[vise-vfs] xml patch failed " + key + ": cache rename";
                remember(key, gen, true);
                log_line(true, result.diagnostic);
                return result;
            }
        }

        if (generation() != gen) {
            result.status = PatchPublishStatus::Superseded;
            result.diagnostic = "[vise-vfs] xml patch superseded " + key;
            return result;
        }
        if (!index.insert_override(key, title_utf8)) {
            result.diagnostic = "[vise-vfs] xml patch failed " + key + ": index rejected cache path";
            remember(key, gen, true);
            log_line(true, result.diagnostic);
            return result;
        }
        if (!remember(key, gen, false)) {
            result.status = PatchPublishStatus::Superseded;
            result.diagnostic = "[vise-vfs] xml patch superseded " + key;
            return result;
        }

        result.status = PatchPublishStatus::Published;
        result.cache_utf8 = final_utf8;
        result.diagnostic = "[vise-vfs] xml patch " + key + " base=" + effective_label + " " +
                            format_patch_conflict_summary(applied.report);
        log_line(false, result.diagnostic);
        if (log_conflicts() && !applied.report.conflicts.empty()) {
            const std::string summary = format_patch_conflict_summary(applied.report);
            std::size_t pos = 0u;
            std::size_t logged = 0u;
            while (pos < summary.size() && logged < 32u) {
                const std::size_t eol = summary.find('\n', pos);
                const std::size_t end = (eol == std::string::npos) ? summary.size() : eol;
                const std::string line = summary.substr(pos, end - pos);
                if (line.rfind("conflict:", 0u) == 0u) {
                    log_line(true, std::string("[vise-vfs] patch ") + line);
                    ++logged;
                }
                if (eol == std::string::npos) {
                    break;
                }
                pos = eol + 1u;
            }
        }
        return result;
    }

private:
    struct FoundFile {
        std::string rel;
        std::filesystem::path abs;
    };

    void log_line(bool warning, const std::string& line) const {
        PatchLogFn fn = nullptr;
        void* user = nullptr;
        {
            std::lock_guard lock(log_mu_);
            fn = log_fn_;
            user = log_user_;
        }
        if (fn != nullptr && !line.empty()) {
            fn(user, warning, line.c_str());
        }
    }

    bool remember(const std::string& key, std::uint64_t gen, bool force_stock) {
        std::unique_lock lock(mu_);
        if (generation_.load(std::memory_order_relaxed) != gen) {
            return false;
        }
        settled_.insert(key);
        if (force_stock) {
            stock_forced_.insert(key);
        } else {
            stock_forced_.erase(key);
        }
        return true;
    }

    void publish_scan(const std::filesystem::path& scan_root,
                      const PatchScanStats& stats,
                      std::map<std::string, std::vector<xml_patch::PatchDocument>> docs,
                      std::map<std::string, std::vector<std::string>> raws) {
        std::unique_lock lock(mu_);
        by_target_ = std::move(docs);
        raw_by_target_ = std::move(raws);
        settled_.clear();
        stock_forced_.clear();
        stats_ = stats;
        mods_root_ = scan_root;
        has_patches_.store(!by_target_.empty(), std::memory_order_release);
        generation_.fetch_add(1u, std::memory_order_acq_rel);
        lock.unlock();
        std::lock_guard gates(gates_mu_);
        gates_.clear();
    }

    static void push_message(PatchScanStats& stats, std::string message) {
        if (stats.messages.size() < 32u) {
            stats.messages.push_back(std::move(message));
        }
    }

    static void collect_tree(const std::filesystem::path& root,
                             const std::filesystem::path& dir,
                             const std::string& prefix,
                             std::vector<std::pair<std::string, std::filesystem::path>>& found,
                             PatchScanStats& stats,
                             std::size_t depth = 0u) {
        if (depth > 4u) {
            return;
        }
        std::error_code ec;
        if (!std::filesystem::is_directory(dir, ec) || ec) {
            return;
        }
        std::error_code link_ec;
        if (std::filesystem::is_symlink(dir, link_ec) && !link_ec) {
            ++stats.skipped;
            return;
        }
        std::filesystem::directory_iterator it(dir, std::filesystem::directory_options::skip_permission_denied, ec);
        const std::filesystem::directory_iterator end{};
        for (; !ec && it != end; it.increment(ec)) {
            const std::filesystem::directory_entry& entry = *it;
            std::error_code entry_ec;
            if (entry.is_symlink(entry_ec) && !entry_ec) {
                ++stats.skipped;
                continue;
            }
            if (entry.is_directory(entry_ec) && !entry_ec) {
                const std::string dir_name = patch_store_detail::ascii_lower_copy(
                    patch_store_detail::path_to_utf8(entry.path().filename()));
                if (dir_name.empty() || dir_name.front() == '.' || dir_name == ".disabled") {
                    continue;
                }
                if (patch_store_detail::within_root(entry.path(), root)) {
                    collect_tree(root, entry.path(), prefix, found, stats, depth + 1u);
                }
                continue;
            }
            entry_ec.clear();
            if (!entry.is_regular_file(entry_ec) || entry_ec) {
                continue;
            }
            const std::string leaf = patch_store_detail::ascii_lower_copy(
                patch_store_detail::path_to_utf8(entry.path().filename()));
            if (leaf.size() < 12u || leaf.compare(leaf.size() - 12u, 12u, ".vpatch.json") != 0) {
                continue;
            }
            if (patch_store_detail::contains_control(leaf) || patch_store_detail::has_dotdot(leaf)) {
                ++stats.skipped;
                ++stats.warnings;
                push_message(stats, leaf + ": rejected path");
                continue;
            }
            if (!patch_store_detail::within_root(entry.path(), root)) {
                ++stats.skipped;
                continue;
            }
            std::error_code rel_ec;
            const std::filesystem::path rel = std::filesystem::relative(entry.path(), root, rel_ec);
            if (rel_ec) {
                ++stats.skipped;
                continue;
            }
            std::string rel_utf8 = prefix.empty()
                ? patch_store_detail::path_to_utf8(rel)
                : (prefix + "/" + patch_store_detail::path_to_generic_utf8(rel));
            if (rel_utf8.empty() || patch_store_detail::contains_control(rel_utf8) ||
                patch_store_detail::has_dotdot(rel_utf8)) {
                ++stats.skipped;
                ++stats.warnings;
                push_message(stats, "rejected patch path");
                continue;
            }
            found.emplace_back(std::move(rel_utf8), entry.path());
        }
    }

    static bool load_one(const std::filesystem::path& root,
                         const std::filesystem::path& path,
                         const std::string& rel_utf8,
                         xml_patch::PatchDocument& doc,
                         std::string& raw,
                         std::string& error) {
        std::error_code ec;
        if (std::filesystem::is_symlink(path, ec) && !ec) {
            error = rel_utf8 + ": symlink rejected";
            return false;
        }
        ec.clear();
        const auto fsize = std::filesystem::file_size(path, ec);
        if (ec || fsize > kMaxPatchFileBytes) {
            error = rel_utf8 + ": file exceeds 1 MiB or is unreadable";
            return false;
        }
        std::ifstream in(path, std::ios::binary);
        if (!in.is_open()) {
            error = rel_utf8 + ": open failed";
            return false;
        }
        raw.assign(static_cast<std::size_t>(fsize), '\0');
        if (fsize > 0u) {
            in.read(raw.data(), static_cast<std::streamsize>(fsize));
            if (in.gcount() != static_cast<std::streamsize>(fsize)) {
                error = rel_utf8 + ": short read";
                return false;
            }
        }
        if (!patch_store_detail::top_level_enabled(raw)) {
            error = "disabled";
            raw.clear();
            return false;
        }
        (void)root;
        if (!xml_patch::parse_patch_document(raw, rel_utf8, doc, error)) {
            if (error.empty()) {
                error = rel_utf8 + ": parse failed";
            } else {
                error = rel_utf8 + ": " + error;
            }
            return false;
        }
        return true;
    }

    mutable std::shared_mutex mu_{};
    mutable std::mutex log_mu_{};
    std::mutex gates_mu_{};
    std::map<std::string, std::vector<xml_patch::PatchDocument>> by_target_{};
    std::map<std::string, std::vector<std::string>> raw_by_target_{};
    std::unordered_map<std::string, std::shared_ptr<std::mutex>> gates_{};
    std::unordered_set<std::string> settled_{};
    std::unordered_set<std::string> stock_forced_{};
    PatchScanStats stats_{};
    std::filesystem::path mods_root_{};
    PatchLogFn log_fn_ = nullptr;
    void* log_user_ = nullptr;
    std::atomic<bool> has_patches_{false};
    std::atomic<bool> log_conflicts_{true};
    std::atomic<std::uint64_t> generation_{1u};
};

} // namespace vise_vfs
