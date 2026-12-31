#pragma once

// Catalog of streamed animation assets published by vise-vfs.
// The JSON parser and store are portable. The optional snapshot bridge
// resolves vise-vfs.asi only on Windows and does not include Windows.h.

#include <algorithm>
#include <cmath>
#include <cstddef>
#include <cstdint>
#include <mutex>
#include <string>
#include <string_view>
#include <utility>
#include <vector>

#if defined(_WIN32) && !defined(PENGVIN_NATIVE)
#  ifndef WIN32_LEAN_AND_MEAN
#    define WIN32_LEAN_AND_MEAN
#  endif
#  ifndef NOMINMAX
#    define NOMINMAX
#  endif
#  include <Windows.h>
#  define VISE_CUSTOM_ANIM_CALL __cdecl
#else
#  define VISE_CUSTOM_ANIM_CALL
#endif

namespace vise_menu::custom_anims {

inline constexpr std::string_view kKindClipDict = "clip_dict";
inline constexpr std::string_view kKindNetworkDef = "network_def";
inline constexpr std::string_view kKindFrameFilter = "frame_filter";
inline constexpr std::string_view kKindMotionMatcher = "motion_matcher";

inline constexpr std::size_t kMaxClipsPerAsset = 512u;
inline constexpr std::size_t kMaxAssets = 512u;
inline constexpr std::size_t kMaxParsedAssets = 4096u;
inline constexpr std::size_t kMaxJsonBytes = 1024u * 1024u;
inline constexpr std::size_t kMaxStringBytes = 4096u;

struct CustomAnimClip {
    std::string name;
    uint32_t hash32 = 0u;
    float duration = 0.0f;
};

struct CustomAnimAsset {
    std::string kind;
    std::string name;
    uint32_t hash32 = 0u;
    uint32_t str_index = 0u;
    bool addon = false;
    std::string path;
    std::vector<CustomAnimClip> clips;
};

// Returned by the exported symbol vise_vfs_get_anim_catalog_v1 (matches plugins/vise-vfs/include/vise_vfs_anim.h).
// copy_snapshot_json writes a NUL-terminated JSON array and returns the full
// byte length excluding the NUL (snprintf convention).
struct vise_vfs_anim_catalog_v1 {
    uint32_t size;
    uint16_t abi_major;
    uint16_t abi_minor;
    uint64_t (VISE_CUSTOM_ANIM_CALL* generation)();
    std::size_t (VISE_CUSTOM_ANIM_CALL* copy_snapshot_json)(char* dst, std::size_t dst_cap);
};

using vise_vfs_get_anim_catalog_v1_fn =
    const vise_vfs_anim_catalog_v1* (VISE_CUSTOM_ANIM_CALL*)();

#if !defined(_WIN32) || defined(PENGVIN_NATIVE)
// PengVIn port: vise-vfs is built into libvise, whose src/lib.rs exports this.
extern "C" const vise_vfs_anim_catalog_v1* vise_vfs_get_anim_catalog_v1();
#endif

[[nodiscard]] inline bool same_asset_key(const CustomAnimAsset& a, const CustomAnimAsset& b) noexcept {
    return a.kind == b.kind && a.hash32 == b.hash32;
}

inline void sort_assets(std::vector<CustomAnimAsset>& assets) {
    std::stable_sort(assets.begin(), assets.end(), [](const CustomAnimAsset& a, const CustomAnimAsset& b) {
        if (a.name != b.name) {
            return a.name < b.name;
        }
        if (a.kind != b.kind) {
            return a.kind < b.kind;
        }
        return a.hash32 < b.hash32;
    });
}

inline void dedupe_and_cap(std::vector<CustomAnimAsset>& items) {
    std::vector<CustomAnimAsset> unique;
    unique.reserve(std::min(items.size(), kMaxAssets));
    for (std::size_t i = items.size(); i > 0u; --i) {
        CustomAnimAsset& candidate = items[i - 1u];
        bool seen = false;
        for (const CustomAnimAsset& kept : unique) {
            if (same_asset_key(kept, candidate)) {
                seen = true;
                break;
            }
        }
        if (!seen) {
            unique.push_back(std::move(candidate));
        }
    }
    std::reverse(unique.begin(), unique.end());
    sort_assets(unique);
    if (unique.size() > kMaxAssets) {
        unique.resize(kMaxAssets);
    }
    items = std::move(unique);
}

namespace detail {

[[nodiscard]] inline float sanitize_duration(double value) noexcept {
    if (!std::isfinite(value) || value < 0.0) {
        return 0.0f;
    }
    const float narrowed = static_cast<float>(value);
    return std::isfinite(narrowed) ? narrowed : 0.0f;
}

class JsonCursor {
public:
    explicit JsonCursor(std::string_view text) noexcept : text_(text) {}

    [[nodiscard]] bool ok() const noexcept { return ok_; }

    [[nodiscard]] bool parse_one(CustomAnimAsset& out) {
        skip_ws();
        if (!parse_asset(out)) {
            return false;
        }
        skip_ws();
        return ok_ && pos_ == text_.size();
    }

    [[nodiscard]] bool parse_array(std::vector<CustomAnimAsset>& out) {
        skip_ws();
        if (!consume('[')) {
            return false;
        }
        skip_ws();
        if (consume(']')) {
            skip_ws();
            return ok_ && pos_ == text_.size();
        }
        while (ok_) {
            if (out.size() >= kMaxParsedAssets) {
                ok_ = false;
                return false;
            }
            CustomAnimAsset asset;
            if (!parse_asset(asset)) {
                return false;
            }
            out.push_back(std::move(asset));
            skip_ws();
            if (consume(']')) {
                break;
            }
            if (!consume(',')) {
                return false;
            }
            skip_ws();
        }
        skip_ws();
        return ok_ && pos_ == text_.size();
    }

private:
    std::string_view text_;
    std::size_t pos_ = 0u;
    int depth_ = 0;
    bool ok_ = true;

    void fail() noexcept { ok_ = false; }

    void skip_ws() noexcept {
        while (ok_ && pos_ < text_.size()) {
            const unsigned char ch = static_cast<unsigned char>(text_[pos_]);
            if (ch != ' ' && ch != '\t' && ch != '\n' && ch != '\r') {
                break;
            }
            ++pos_;
        }
    }

    [[nodiscard]] bool consume(char expected) {
        if (!ok_ || pos_ >= text_.size() || text_[pos_] != expected) {
            return false;
        }
        ++pos_;
        return true;
    }

    [[nodiscard]] bool parse_asset(CustomAnimAsset& out) {
        if (!consume('{')) {
            fail();
            return false;
        }
        if (++depth_ > 8) {
            fail();
            return false;
        }
        skip_ws();
        bool have_kind = false;
        bool have_name = false;
        bool have_hash = false;
        if (!consume('}')) {
            while (ok_) {
                std::string key;
                if (!parse_string(key)) {
                    --depth_;
                    return false;
                }
                skip_ws();
                if (!consume(':')) {
                    fail();
                    --depth_;
                    return false;
                }
                skip_ws();
                if (!assign_field(out, key, have_kind, have_name, have_hash)) {
                    --depth_;
                    return false;
                }
                skip_ws();
                if (consume('}')) {
                    break;
                }
                if (!consume(',')) {
                    fail();
                    --depth_;
                    return false;
                }
                skip_ws();
            }
        }
        --depth_;
        if (!ok_ || !have_kind || !have_name || !have_hash || out.kind.empty()) {
            fail();
            return false;
        }
        return true;
    }

    [[nodiscard]] bool assign_field(CustomAnimAsset& out, const std::string& key,
                                    bool& have_kind, bool& have_name, bool& have_hash) {
        if (key == "kind") {
            if (!parse_string(out.kind)) {
                return false;
            }
            have_kind = true;
            return ok_;
        }
        if (key == "name") {
            if (!parse_string(out.name)) {
                return false;
            }
            have_name = true;
            return ok_;
        }
        if (key == "hash32") {
            uint32_t value = 0u;
            if (!parse_u32(value)) {
                return false;
            }
            out.hash32 = value;
            have_hash = true;
            return true;
        }
        if (key == "str_index") {
            return parse_u32(out.str_index);
        }
        if (key == "addon") {
            return parse_bool(out.addon);
        }
        if (key == "path") {
            return parse_string(out.path);
        }
        if (key == "clips") {
            return parse_clips(out.clips);
        }
        return skip_value();
    }

    [[nodiscard]] bool parse_clips(std::vector<CustomAnimClip>& clips) {
        clips.clear();
        if (!consume('[')) {
            fail();
            return false;
        }
        if (++depth_ > 8) {
            fail();
            return false;
        }
        skip_ws();
        if (consume(']')) {
            --depth_;
            return true;
        }
        while (ok_) {
            CustomAnimClip clip;
            if (!parse_clip(clip)) {
                --depth_;
                return false;
            }
            if (clips.size() < kMaxClipsPerAsset) {
                clips.push_back(std::move(clip));
            }
            skip_ws();
            if (consume(']')) {
                break;
            }
            if (!consume(',')) {
                fail();
                --depth_;
                return false;
            }
            skip_ws();
        }
        --depth_;
        return ok_;
    }

    [[nodiscard]] bool parse_clip(CustomAnimClip& clip) {
        if (!consume('{')) {
            fail();
            return false;
        }
        if (++depth_ > 8) {
            fail();
            return false;
        }
        skip_ws();
        if (consume('}')) {
            --depth_;
            return true;
        }
        while (ok_) {
            std::string key;
            if (!parse_string(key)) {
                --depth_;
                return false;
            }
            skip_ws();
            if (!consume(':')) {
                fail();
                --depth_;
                return false;
            }
            skip_ws();
            if (key == "name") {
                if (!parse_string(clip.name)) {
                    --depth_;
                    return false;
                }
            } else if (key == "hash32") {
                if (!parse_u32(clip.hash32)) {
                    --depth_;
                    return false;
                }
            } else if (key == "duration") {
                double value = 0.0;
                if (!parse_number(value)) {
                    --depth_;
                    return false;
                }
                clip.duration = sanitize_duration(value);
            } else if (!skip_value()) {
                --depth_;
                return false;
            }
            skip_ws();
            if (consume('}')) {
                break;
            }
            if (!consume(',')) {
                fail();
                --depth_;
                return false;
            }
            skip_ws();
        }
        --depth_;
        return ok_;
    }

    [[nodiscard]] bool parse_string(std::string& out) {
        out.clear();
        if (!consume('"')) {
            fail();
            return false;
        }
        while (ok_ && pos_ < text_.size()) {
            const char ch = text_[pos_++];
            if (ch == '"') {
                return true;
            }
            if (static_cast<unsigned char>(ch) < 0x20u) {
                fail();
                return false;
            }
            if (ch != '\\') {
                if (out.size() >= kMaxStringBytes) {
                    fail();
                    return false;
                }
                out.push_back(ch);
                continue;
            }
            if (pos_ >= text_.size()) {
                fail();
                return false;
            }
            const char esc = text_[pos_++];
            char decoded = 0;
            switch (esc) {
            case '"':
            case '\\':
            case '/':
                decoded = esc;
                break;
            case 'n':
                decoded = '\n';
                break;
            case 'r':
                decoded = '\r';
                break;
            case 't':
                decoded = '\t';
                break;
            case 'u':
                if (!parse_unicode_escape(out)) {
                    return false;
                }
                continue;
            default:
                fail();
                return false;
            }
            if (out.size() >= kMaxStringBytes) {
                fail();
                return false;
            }
            out.push_back(decoded);
        }
        fail();
        return false;
    }

    [[nodiscard]] bool parse_unicode_escape(std::string& out) {
        uint32_t cp = 0u;
        if (!read_hex4(cp)) {
            return false;
        }
        if (cp >= 0xD800u && cp <= 0xDBFFu) {
            if (pos_ + 2u > text_.size() || text_[pos_] != '\\' || text_[pos_ + 1u] != 'u') {
                fail();
                return false;
            }
            pos_ += 2u;
            uint32_t low = 0u;
            if (!read_hex4(low) || low < 0xDC00u || low > 0xDFFFu) {
                fail();
                return false;
            }
            cp = 0x10000u + (((cp - 0xD800u) << 10u) | (low - 0xDC00u));
        } else if (cp >= 0xDC00u && cp <= 0xDFFFu) {
            fail();
            return false;
        }
        return append_utf8(out, cp);
    }

    [[nodiscard]] bool read_hex4(uint32_t& out) {
        if (pos_ + 4u > text_.size()) {
            fail();
            return false;
        }
        uint32_t value = 0u;
        for (int n = 0; n < 4; ++n) {
            const unsigned char ch = static_cast<unsigned char>(text_[pos_++]);
            uint32_t nib = 0u;
            if (ch >= '0' && ch <= '9') {
                nib = static_cast<uint32_t>(ch - '0');
            } else if (ch >= 'a' && ch <= 'f') {
                nib = static_cast<uint32_t>(10 + (ch - 'a'));
            } else if (ch >= 'A' && ch <= 'F') {
                nib = static_cast<uint32_t>(10 + (ch - 'A'));
            } else {
                fail();
                return false;
            }
            value = (value << 4u) | nib;
        }
        out = value;
        return true;
    }

    [[nodiscard]] bool append_utf8(std::string& out, uint32_t cp) {
        char buf[4];
        int len = 0;
        if (cp <= 0x7Fu) {
            buf[0] = static_cast<char>(cp);
            len = 1;
        } else if (cp <= 0x7FFu) {
            buf[0] = static_cast<char>(0xC0u | (cp >> 6u));
            buf[1] = static_cast<char>(0x80u | (cp & 0x3Fu));
            len = 2;
        } else if (cp <= 0xFFFFu) {
            buf[0] = static_cast<char>(0xE0u | (cp >> 12u));
            buf[1] = static_cast<char>(0x80u | ((cp >> 6u) & 0x3Fu));
            buf[2] = static_cast<char>(0x80u | (cp & 0x3Fu));
            len = 3;
        } else if (cp <= 0x10FFFFu) {
            buf[0] = static_cast<char>(0xF0u | (cp >> 18u));
            buf[1] = static_cast<char>(0x80u | ((cp >> 12u) & 0x3Fu));
            buf[2] = static_cast<char>(0x80u | ((cp >> 6u) & 0x3Fu));
            buf[3] = static_cast<char>(0x80u | (cp & 0x3Fu));
            len = 4;
        } else {
            fail();
            return false;
        }
        if (out.size() + static_cast<std::size_t>(len) > kMaxStringBytes) {
            fail();
            return false;
        }
        out.append(buf, buf + len);
        return true;
    }

    [[nodiscard]] bool parse_u32(uint32_t& out) {
        double value = 0.0;
        if (!parse_number(value)) {
            return false;
        }
        if (!std::isfinite(value) || value < 0.0 || value > 4294967295.0) {
            fail();
            return false;
        }
        const auto truncated = static_cast<uint32_t>(value);
        if (static_cast<double>(truncated) != value) {
            fail();
            return false;
        }
        out = truncated;
        return true;
    }

    [[nodiscard]] bool parse_number(double& out) {
        if (!ok_ || pos_ >= text_.size()) {
            fail();
            return false;
        }
        const std::size_t start = pos_;
        if (text_[pos_] == '-') {
            ++pos_;
        }
        if (pos_ >= text_.size() || text_[pos_] < '0' || text_[pos_] > '9') {
            fail();
            return false;
        }
        if (text_[pos_] == '0') {
            ++pos_;
        } else {
            while (pos_ < text_.size() && text_[pos_] >= '0' && text_[pos_] <= '9') {
                ++pos_;
            }
        }
        if (pos_ < text_.size() && text_[pos_] == '.') {
            ++pos_;
            if (pos_ >= text_.size() || text_[pos_] < '0' || text_[pos_] > '9') {
                fail();
                return false;
            }
            while (pos_ < text_.size() && text_[pos_] >= '0' && text_[pos_] <= '9') {
                ++pos_;
            }
        }
        if (pos_ < text_.size() && (text_[pos_] == 'e' || text_[pos_] == 'E')) {
            ++pos_;
            if (pos_ < text_.size() && (text_[pos_] == '+' || text_[pos_] == '-')) {
                ++pos_;
            }
            if (pos_ >= text_.size() || text_[pos_] < '0' || text_[pos_] > '9') {
                fail();
                return false;
            }
            while (pos_ < text_.size() && text_[pos_] >= '0' && text_[pos_] <= '9') {
                ++pos_;
            }
        }
        try {
            out = std::stod(std::string(text_.substr(start, pos_ - start)));
        } catch (...) {
            fail();
            return false;
        }
        return true;
    }

    [[nodiscard]] bool parse_bool(bool& out) {
        if (text_.substr(pos_, 4) == "true") {
            pos_ += 4u;
            out = true;
            return true;
        }
        if (text_.substr(pos_, 5) == "false") {
            pos_ += 5u;
            out = false;
            return true;
        }
        fail();
        return false;
    }

    [[nodiscard]] bool skip_value() {
        if (!ok_ || pos_ >= text_.size()) {
            fail();
            return false;
        }
        const char ch = text_[pos_];
        if (ch == '"') {
            std::string ignored;
            return parse_string(ignored);
        }
        if (ch == '{') {
            return skip_object();
        }
        if (ch == '[') {
            return skip_array();
        }
        if (ch == 't' || ch == 'f') {
            bool ignored = false;
            return parse_bool(ignored);
        }
        if (ch == 'n' && text_.substr(pos_, 4) == "null") {
            pos_ += 4u;
            return true;
        }
        if (ch == '-' || (ch >= '0' && ch <= '9')) {
            double ignored = 0.0;
            return parse_number(ignored);
        }
        fail();
        return false;
    }

    [[nodiscard]] bool skip_object() {
        if (!consume('{') || ++depth_ > 8) {
            fail();
            return false;
        }
        skip_ws();
        if (consume('}')) {
            --depth_;
            return true;
        }
        while (ok_) {
            std::string ignored;
            if (!parse_string(ignored) || !consume_colon_and_value()) {
                --depth_;
                return false;
            }
            skip_ws();
            if (consume('}')) {
                --depth_;
                return true;
            }
            if (!consume(',')) {
                fail();
                --depth_;
                return false;
            }
            skip_ws();
        }
        --depth_;
        return false;
    }

    [[nodiscard]] bool skip_array() {
        if (!consume('[') || ++depth_ > 8) {
            fail();
            return false;
        }
        skip_ws();
        if (consume(']')) {
            --depth_;
            return true;
        }
        while (ok_) {
            if (!skip_value()) {
                --depth_;
                return false;
            }
            skip_ws();
            if (consume(']')) {
                --depth_;
                return true;
            }
            if (!consume(',')) {
                fail();
                --depth_;
                return false;
            }
            skip_ws();
        }
        --depth_;
        return false;
    }

    [[nodiscard]] bool consume_colon_and_value() {
        skip_ws();
        if (!consume(':')) {
            fail();
            return false;
        }
        skip_ws();
        return skip_value();
    }
};

} // namespace detail

class CustomAnimCatalog {
public:
    [[nodiscard]] bool apply_registered_json(std::string_view json) {
        if (json.size() > kMaxJsonBytes) {
            return false;
        }
        CustomAnimAsset asset;
        detail::JsonCursor cursor(json);
        if (!cursor.parse_one(asset)) {
            return false;
        }
        std::lock_guard<std::mutex> lock(mutex_);
        for (CustomAnimAsset& existing : assets_) {
            if (same_asset_key(existing, asset)) {
                existing = std::move(asset);
                sort_assets(assets_);
                return true;
            }
        }
        if (assets_.size() >= kMaxAssets) {
            return true;
        }
        assets_.push_back(std::move(asset));
        sort_assets(assets_);
        return true;
    }

    [[nodiscard]] bool apply_snapshot_json(std::string_view json) {
        if (json.size() > kMaxJsonBytes) {
            return false;
        }
        std::vector<CustomAnimAsset> parsed;
        detail::JsonCursor cursor(json);
        if (!cursor.parse_array(parsed)) {
            return false;
        }
        dedupe_and_cap(parsed);
        std::lock_guard<std::mutex> lock(mutex_);
        assets_ = std::move(parsed);
        return true;
    }

    [[nodiscard]] std::vector<CustomAnimAsset> assets() const {
        std::lock_guard<std::mutex> lock(mutex_);
        return assets_;
    }

    [[nodiscard]] std::size_t clip_dict_count() const { return count_kind(kKindClipDict); }
    [[nodiscard]] std::size_t network_def_count() const { return count_kind(kKindNetworkDef); }
    [[nodiscard]] std::size_t frame_filter_count() const { return count_kind(kKindFrameFilter); }

    // `force` re-copies the snapshot even when the VFS generation is unchanged.
    [[nodiscard]] bool refresh_from_vfs_dll(bool force = false) {
#if !defined(_WIN32) || defined(PENGVIN_NATIVE)
        // PengVIn: vise-vfs is built into libvise, this library.
        vise_vfs_get_anim_catalog_v1_fn getter = &vise_vfs_get_anim_catalog_v1;
#else
        HMODULE module = GetModuleHandleA("vise-vfs.asi");
        if (module == nullptr) {
            return false;
        }
        auto* getter = reinterpret_cast<vise_vfs_get_anim_catalog_v1_fn>(
            reinterpret_cast<void*>(GetProcAddress(module, "vise_vfs_get_anim_catalog_v1")));
#endif
        if (getter == nullptr) {
            return false;
        }
        const vise_vfs_anim_catalog_v1* api = getter();
        if (api == nullptr || api->size < sizeof(vise_vfs_anim_catalog_v1) || api->abi_major != 1u ||
            api->generation == nullptr || api->copy_snapshot_json == nullptr) {
            return false;
        }
        const uint64_t generation = api->generation();
        {
            std::lock_guard<std::mutex> lock(mutex_);
            if (!force && have_vfs_generation_ && generation == vfs_generation_) {
                return true;
            }
        }
        const std::size_t needed = api->copy_snapshot_json(nullptr, 0u);
        if (needed == 0u || needed > kMaxJsonBytes) {
            return false;
        }
        std::vector<char> buffer(needed + 1u, '\0');
        const std::size_t written = api->copy_snapshot_json(buffer.data(), buffer.size());
        if (written == 0u) {
            return false;
        }
        const std::size_t clamped = (std::min)(written, buffer.size() - 1u);
        if (!apply_snapshot_json(std::string_view(buffer.data(), clamped))) {
            return false;
        }
        std::lock_guard<std::mutex> lock(mutex_);
        vfs_generation_ = generation;
        have_vfs_generation_ = true;
        return true;
    }

private:
    [[nodiscard]] std::size_t count_kind(std::string_view kind) const {
        std::lock_guard<std::mutex> lock(mutex_);
        std::size_t count = 0u;
        for (const CustomAnimAsset& asset : assets_) {
            if (asset.kind == kind) {
                ++count;
            }
        }
        return count;
    }

    mutable std::mutex mutex_;
    std::vector<CustomAnimAsset> assets_;
    // Read and written only by the Windows VFS refresh above.
    [[maybe_unused]] uint64_t vfs_generation_ = 0u;
    [[maybe_unused]] bool have_vfs_generation_ = false;
};

} // namespace vise_menu::custom_anims
