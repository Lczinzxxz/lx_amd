#pragma once

// PengVIn port: vise.ini reading as core_dll.cpp does it (TraceConfig, load_runtime_config), copied
// unchanged. The shared parse_core_config rejects the whole file on an unknown section, so the runtime's
// private [tracer] section is read here and blanked in place (line numbers kept for the parser's
// diagnostics) before the rest is parsed.

#include <vise/core_config.hpp>

#include <algorithm>
#include <filesystem>
#include <fstream>
#include <string>
#include <string_view>
#include <system_error>

namespace vise::port {

struct TraceConfig {
    bool enabled = false;
    bool unnamed_only = false;
    bool dump = false;
    std::string file = "vise_native_trace.log";
};

inline vise::core::CoreConfigResult load_runtime_config(const std::filesystem::path& path, TraceConfig& trace)
{
    std::error_code ec;
    const auto size = std::filesystem::file_size(path, ec);
    if (ec || size > 256u * 1024u)
        return vise::core::load_core_config_file(path);
    std::ifstream in(path, std::ios::binary);
    std::string text(static_cast<size_t>(size), '\0');
    if (!in.read(text.data(), static_cast<std::streamsize>(size)) ||
        text.find('\0') != std::string::npos)
        return vise::core::load_core_config_file(path);

    const auto trim = [](std::string_view s) {
        const auto first = s.find_first_not_of(" \t\r");
        return first == s.npos ? std::string_view{} :
            s.substr(first, s.find_last_not_of(" \t\r") - first + 1);
    };
    bool section = false;
    for (size_t pos = text.starts_with("\xef\xbb\xbf") ? 3u : 0u; pos < text.size();) {
        const auto end = std::min(text.find('\n', pos), text.size());
        std::string_view line(text.data() + pos, end - pos);
        line = vise::core::strip_config_comment(line);
        if (line.starts_with('['))
            section = line == "[tracer]";
        if (section) {
            const auto eq = line.find('=');
            if (eq != line.npos) {
                const auto key = trim(line.substr(0, eq));
                auto value = trim(line.substr(eq + 1));
                if (value.size() >= 2 && value.front() == '"' && value.back() == '"')
                    value = value.substr(1, value.size() - 2);
                const bool on = value == "true" || value == "1";
                if (key == "enabled")
                    trace.enabled = on;
                else if (key == "unnamed_only")
                    trace.unnamed_only = on;
                else if (key == "dump_on_shutdown")
                    trace.dump = on;
                else if (key == "log_file" && !value.empty())
                    trace.file = value;
            }
            std::fill_n(text.data() + pos, end - pos, ' ');
        }
        pos = end + 1;
    }
    auto result = vise::core::parse_core_config(text);
    result.file_found = true;
    return result;
}

} // namespace vise::port
