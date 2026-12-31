#pragma once

// Paths inside a package folder (`ranges/`, `tables/`): how a manifest names a file,
// and how that file is reached without leaving the folder.

#include "vfs_index.hpp"

#include <vise/mod_package.hpp>

#include <cstddef>
#include <filesystem>
#include <string>
#include <string_view>

namespace vise_vfs::package_paths {

inline constexpr std::size_t kMaxPathBytes = kRageLocalMaxPathBytes;

// A relative path inside a known root: `/` or `\` separators, no empty, `.` or `..`
// segment, no drive, mount prefix or stream name (`:`), no control characters, at
// most kMaxPathBytes bytes, valid UTF-8 (a Windows path cannot be built from anything
// else). `out` uses `/` and keeps the author's case.
[[nodiscard]] inline bool normalize_relative(std::string_view raw, std::string& out, std::string& error) {
    out.clear();
    if (raw.empty()) {
        error = "empty path";
        return false;
    }
    if (!vise::mod_package::detail::valid_utf8(raw)) {
        error = "not valid UTF-8";
        return false;
    }
    if (raw.size() > kMaxPathBytes) {
        error = "path longer than 250 bytes";
        return false;
    }
    if (raw.front() == '/' || raw.front() == '\\') {
        error = "absolute path";
        return false;
    }
    std::size_t start = 0u;
    while (start <= raw.size()) {
        std::size_t end = start;
        while (end < raw.size() && raw[end] != '/' && raw[end] != '\\') {
            ++end;
        }
        const std::string_view seg = raw.substr(start, end - start);
        if (seg.empty()) {
            error = "empty path segment";
            return false;
        }
        if (seg == "." || seg == "..") {
            error = "'.' or '..' segment";
            return false;
        }
        for (const char ch : seg) {
            const auto uc = static_cast<unsigned char>(ch);
            if (uc < 0x20u || uc == 0x7Fu || ch == ':' || ch == '*' || ch == '?' || ch == '"' || ch == '<' ||
                ch == '>' || ch == '|') {
                error = "character not allowed in a path";
                return false;
            }
        }
        if (!out.empty()) {
            out.push_back('/');
        }
        out.append(seg);
        if (end == raw.size()) {
            break;
        }
        start = end + 1u;
    }
    return true;
}

inline std::string path_utf8(const std::filesystem::path& p) {
    const auto u8 = p.u8string();
    return std::string(reinterpret_cast<const char*>(u8.data()), u8.size());
}

inline std::filesystem::path utf8_path(std::string_view utf8) {
    return std::filesystem::path(std::u8string_view(reinterpret_cast<const char8_t*>(utf8.data()), utf8.size()));
}

// `data_path` (= `dir` / `rel`) has no symbolic link or reparse point on the way
// down from `dir`, and once resolved it is still inside `dir`.
[[nodiscard]] inline bool contained_data_file(const std::filesystem::path& dir, std::string_view rel,
                                              const std::filesystem::path& data_path) {
    if (vise::mod_package::is_link_or_reparse_point(dir)) {
        return false;
    }
    std::filesystem::path walk = dir;
    for (const auto& part : utf8_path(rel)) {
        walk /= part;
        if (vise::mod_package::is_link_or_reparse_point(walk)) {
            return false;
        }
    }
    std::string reason;
    return vise::mod_package::contained_regular_file(data_path, dir, reason);
}

}  // namespace vise_vfs::package_paths
