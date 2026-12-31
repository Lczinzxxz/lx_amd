#pragma once

#include <algorithm>
#include <cctype>
#include <cstdint>
#include <filesystem>
#include <fstream>
#include <string>
#include <string_view>

namespace vise_vfs {

struct VfsConfig {
    bool enabled = true;
    bool enable_stream_overrides = true;
    bool log_redirects = false;
    bool log_first_hits = true;
    bool allow_rpf_overrides = true;
    bool enable_xml_patches = true;
    bool log_patch_conflicts = true;
    bool enable_package_assets = true;
    // packages/<id>/tables/: shared-table merges served in place of the stock entries.
    bool enable_table_merge = true;
    // Opt-in. When false the fiDevice detour does a single relaxed atomic load.
    bool log_meta_paths = false;
    std::string mods_dir = "mods";
    std::string stream_dir = "mods/stream";
    std::string packages_dir = "packages";
    std::size_t max_files = 65536u;
};

namespace detail {

inline constexpr bool is_ascii_space(char ch) noexcept {
    return ch == ' ' || ch == '\t' || ch == '\r' || ch == '\n' || ch == '\v' || ch == '\f';
}

inline constexpr char to_lower_ascii_char(char ch) noexcept {
    return (ch >= 'A' && ch <= 'Z') ? static_cast<char>(ch + ('a' - 'A')) : ch;
}

inline std::string_view trim_ascii(std::string_view sv) noexcept {
    while (!sv.empty() && is_ascii_space(sv.front())) {
        sv.remove_prefix(1u);
    }
    while (!sv.empty() && is_ascii_space(sv.back())) {
        sv.remove_suffix(1u);
    }
    return sv;
}

inline std::string to_lower_ascii(std::string_view sv) {
    std::string out;
    out.reserve(sv.size());
    for (const char ch : sv) {
        out.push_back(to_lower_ascii_char(ch));
    }
    return out;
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

inline std::string_view strip_inline_comment(std::string_view line) noexcept {
    char quote = '\0';
    for (std::size_t i = 0u; i < line.size(); ++i) {
        const char ch = line[i];
        if (quote != '\0') {
            if (ch == quote) {
                quote = '\0';
            }
            continue;
        }
        if (ch == '"' || ch == '\'') {
            quote = ch;
        } else if (ch == '#' || ch == ';') {
            return line.substr(0u, i);
        }
    }
    return line;
}

inline std::string_view unquote_path(std::string_view val) noexcept {
    std::string_view cleaned = trim_ascii(val);
    if (cleaned.size() >= 2u &&
        ((cleaned.front() == '"' && cleaned.back() == '"') ||
         (cleaned.front() == '\'' && cleaned.back() == '\''))) {
        cleaned = trim_ascii(cleaned.substr(1u, cleaned.size() - 2u));
    }
    if (cleaned.empty() || has_control_chars(cleaned)) {
        return {};
    }
    return cleaned;
}

inline bool parse_bool(std::string_view raw, bool fallback) noexcept {
    const std::string lower = to_lower_ascii(trim_ascii(raw));
    if (lower == "1" || lower == "true" || lower == "yes" || lower == "on") {
        return true;
    }
    if (lower == "0" || lower == "false" || lower == "no" || lower == "off") {
        return false;
    }
    return fallback;
}

inline std::size_t parse_size(std::string_view raw, std::size_t fallback,
                              std::size_t min_val, std::size_t max_val) noexcept {
    const std::string_view trimmed = trim_ascii(raw);
    if (trimmed.empty()) {
        return fallback;
    }
    std::size_t acc = 0u;
    bool saturated = false;
    for (const char ch : trimmed) {
        if (ch < '0' || ch > '9') {
            return fallback;
        }
        if (saturated) {
            continue;
        }
        const std::size_t digit = static_cast<std::size_t>(ch - '0');
        if (digit > max_val || acc > (max_val - digit) / 10u) {
            acc = max_val;
            saturated = true;
        } else {
            acc = acc * 10u + digit;
        }
    }
    return std::clamp(acc, min_val, max_val);
}

} // namespace detail

// True for normalized or raw RAGE virtual paths the tuning tracer should keep:
// suffixes .meta .xml .ymt .zmt .pso .dat .json .rbf .bin, or a /data/ or /tune/ segment.
// Texture and audio paths (.ytd, .awc, ...) do not match unless they sit under those segments.
inline bool is_meta_trace_path(std::string_view raw) noexcept {
    if (raw.empty() || raw.size() > 1024u) {
        return false;
    }
    auto lower_at = [](std::string_view sv, std::size_t i) noexcept {
        return detail::to_lower_ascii_char(sv[i]);
    };
    auto is_slash = [](char ch) noexcept { return ch == '/' || ch == '\\'; };

    constexpr std::string_view kExts[] = {
        ".meta", ".xml", ".ymt", ".zmt", ".pso", ".dat", ".json", ".rbf", ".bin"
    };
    std::size_t name_begin = 0u;
    for (std::size_t i = 0u; i < raw.size(); ++i) {
        if (is_slash(raw[i])) {
            name_begin = i + 1u;
        }
    }
    const std::string_view name = raw.substr(name_begin);
    const std::size_t dot = name.rfind('.');
    if (dot != std::string_view::npos) {
        const std::string_view ext = name.substr(dot);
        for (const std::string_view want : kExts) {
            if (ext.size() != want.size()) {
                continue;
            }
            bool match = true;
            for (std::size_t i = 0u; i < ext.size(); ++i) {
                if (lower_at(ext, i) != want[i]) {
                    match = false;
                    break;
                }
            }
            if (match) {
                return true;
            }
        }
    }

    constexpr std::string_view kSegs[] = {"data", "tune"};
    for (const std::string_view seg : kSegs) {
        for (std::size_t i = 0u; i + seg.size() + 2u <= raw.size(); ++i) {
            if (!is_slash(raw[i]) || !is_slash(raw[i + seg.size() + 1u])) {
                continue;
            }
            bool match = true;
            for (std::size_t j = 0u; j < seg.size(); ++j) {
                if (lower_at(raw, i + 1u + j) != seg[j]) {
                    match = false;
                    break;
                }
            }
            if (match) {
                return true;
            }
        }
    }
    return false;
}

inline VfsConfig parse_config_text(std::string_view text) {
    VfsConfig cfg{};
    // Strip optional UTF-8 BOM
    if (text.size() >= 3u &&
        static_cast<unsigned char>(text[0]) == 0xEFu &&
        static_cast<unsigned char>(text[1]) == 0xBBu &&
        static_cast<unsigned char>(text[2]) == 0xBFu) {
        text.remove_prefix(3u);
    }

    bool in_vfs_section = true;
    std::size_t pos = 0u;
    while (pos < text.size()) {
        std::size_t eol = text.find('\n', pos);
        if (eol == std::string_view::npos) {
            eol = text.size();
        }
        std::string_view line = text.substr(pos, eol - pos);
        pos = (eol < text.size()) ? (eol + 1u) : text.size();

        line = detail::trim_ascii(detail::strip_inline_comment(line));
        if (line.empty()) {
            continue;
        }
        if (line.front() == '[') {
            const std::size_t close = line.find(']');
            if (close != std::string_view::npos) {
                const std::string section = detail::to_lower_ascii(
                    detail::trim_ascii(line.substr(1u, close - 1u)));
                in_vfs_section = (section == "vfs");
            }
            continue;
        }
        if (!in_vfs_section) {
            continue;
        }

        const std::size_t eq = line.find('=');
        if (eq == std::string_view::npos) {
            continue;
        }
        const std::string key = detail::to_lower_ascii(detail::trim_ascii(line.substr(0u, eq)));
        const std::string_view val = detail::trim_ascii(line.substr(eq + 1u));

        if (key == "enabled") {
            cfg.enabled = detail::parse_bool(val, cfg.enabled);
        } else if (key == "enable_stream_overrides") {
            cfg.enable_stream_overrides = detail::parse_bool(val, cfg.enable_stream_overrides);
        } else if (key == "log_redirects") {
            cfg.log_redirects = detail::parse_bool(val, cfg.log_redirects);
        } else if (key == "log_first_hits") {
            cfg.log_first_hits = detail::parse_bool(val, cfg.log_first_hits);
        } else if (key == "allow_rpf_overrides") {
            cfg.allow_rpf_overrides = detail::parse_bool(val, cfg.allow_rpf_overrides);
        } else if (key == "enable_xml_patches") {
            cfg.enable_xml_patches = detail::parse_bool(val, cfg.enable_xml_patches);
        } else if (key == "log_patch_conflicts") {
            cfg.log_patch_conflicts = detail::parse_bool(val, cfg.log_patch_conflicts);
        } else if (key == "enable_package_assets") {
            cfg.enable_package_assets = detail::parse_bool(val, cfg.enable_package_assets);
        } else if (key == "enable_table_merge") {
            cfg.enable_table_merge = detail::parse_bool(val, cfg.enable_table_merge);
        } else if (key == "log_meta_paths") {
            cfg.log_meta_paths = detail::parse_bool(val, cfg.log_meta_paths);
        } else if (key == "mods_dir") {
            const std::string_view cleaned = detail::unquote_path(val);
            if (!cleaned.empty()) {
                cfg.mods_dir.assign(cleaned);
            }
        } else if (key == "stream_dir") {
            const std::string_view cleaned = detail::unquote_path(val);
            if (!cleaned.empty()) {
                cfg.stream_dir.assign(cleaned);
            }
        } else if (key == "packages_dir") {
            const std::string_view cleaned = detail::unquote_path(val);
            if (!cleaned.empty()) {
                cfg.packages_dir.assign(cleaned);
            }
        } else if (key == "max_files") {
            cfg.max_files = detail::parse_size(val, cfg.max_files, 16u, 524288u);
        }
    }
    return cfg;
}

inline VfsConfig load_config_file(const std::filesystem::path& path, bool* out_found = nullptr) {
    constexpr std::uintmax_t kMaxConfigBytes = 1024u * 1024u;
    if (out_found != nullptr) {
        *out_found = false;
    }
    std::error_code ec;
    if (!std::filesystem::is_regular_file(path, ec) || ec) {
        return VfsConfig{};
    }
    const auto fsize = std::filesystem::file_size(path, ec);
    if (ec || fsize > kMaxConfigBytes) {
        return VfsConfig{};
    }
    std::ifstream in(path, std::ios::binary);
    if (!in.is_open()) {
        return VfsConfig{};
    }
    std::string content;
    content.reserve(static_cast<std::size_t>(fsize));
    char chunk[4096];
    while (in) {
        in.read(chunk, sizeof(chunk));
        const std::streamsize got = in.gcount();
        if (got > 0) {
            if (content.size() + static_cast<std::size_t>(got) > kMaxConfigBytes) {
                return VfsConfig{};
            }
            content.append(chunk, static_cast<std::size_t>(got));
        }
    }
    if (in.bad()) {
        return VfsConfig{};
    }
    if (out_found != nullptr) {
        *out_found = true;
    }
    return parse_config_text(content);
}

} // namespace vise_vfs
