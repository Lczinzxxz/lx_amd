#include <vise/core_config.hpp>

#include <algorithm>
#include <charconv>
#include <cstddef>
#include <cstdint>
#include <cstdlib>
#include <filesystem>
#include <fstream>
#include <string>
#include <string_view>
#include <system_error>
#include <utility>

#ifdef _WIN32
#  ifndef WIN32_LEAN_AND_MEAN
#    define WIN32_LEAN_AND_MEAN
#  endif
#  ifndef NOMINMAX
#    define NOMINMAX
#  endif
#  include <windows.h>
#endif

namespace vise::core {

namespace {

constexpr uint32_t min_tick_hz = 1u;
constexpr uint32_t max_tick_hz = 240u;
constexpr uint32_t min_poll_interval_ms = 5u;
constexpr uint32_t max_poll_interval_ms = 1000u;
constexpr std::size_t max_config_file_bytes = 256u * 1024u;
constexpr std::size_t max_dev_bridge_token_bytes = 512u;

bool is_valid_dev_bridge_token(std::string_view token) noexcept
{
    if (token.size() > max_dev_bridge_token_bytes)
        return false;
    for (char ch : token) {
        const auto byte = static_cast<unsigned char>(ch);
        if (byte < 0x20u || byte == 0x7Fu)
            return false;
    }
    return true;
}

std::string_view unquote_ascii(std::string_view value) noexcept
{
    if (value.size() >= 2u && value.front() == '"' && value.back() == '"')
        return value.substr(1u, value.size() - 2u);
    return value;
}

bool read_env_var(const char* name, std::string& out)
{
    out.clear();
#ifdef _WIN32
    SetLastError(0u);
    const DWORD needed = GetEnvironmentVariableA(name, nullptr, 0u);
    if (needed == 0u)
        return GetLastError() != ERROR_ENVVAR_NOT_FOUND;
    std::string buf(static_cast<std::size_t>(needed), '\0');
    const DWORD wrote = GetEnvironmentVariableA(name, buf.data(), needed);
    if (wrote == 0u && GetLastError() == ERROR_ENVVAR_NOT_FOUND)
        return false;
    buf.resize(static_cast<std::size_t>(wrote));
    out = std::move(buf);
    return true;
#else
    const char* raw = std::getenv(name);
    if (raw == nullptr)
        return false;
    out.assign(raw);
    return true;
#endif
}

bool is_ascii_whitespace(char ch) noexcept
{
    return ch == ' ' || ch == '\t' || ch == '\r';
}

std::string_view trim_ascii(std::string_view text) noexcept
{
    while (!text.empty() && is_ascii_whitespace(text.front()))
        text.remove_prefix(1u);
    while (!text.empty() && is_ascii_whitespace(text.back()))
        text.remove_suffix(1u);
    return text;
}

std::string to_ascii_lower(std::string_view text)
{
    std::string out;
    out.reserve(text.size());
    for (char ch : text) {
        if (ch >= 'A' && ch <= 'Z')
            out.push_back(static_cast<char>(ch - 'A' + 'a'));
        else
            out.push_back(ch);
    }
    return out;
}

std::u8string to_u8string(std::string_view text)
{
    std::u8string out;
    out.reserve(text.size());
    for (char ch : text)
        out.push_back(static_cast<char8_t>(static_cast<unsigned char>(ch)));
    return out;
}

bool parse_u32_in_range(std::string_view text, uint32_t min_value, uint32_t max_value,
                        uint32_t& out_value) noexcept
{
    if (text.empty())
        return false;

    for (char ch : text) {
        if (ch < '0' || ch > '9')
            return false;
    }

    uint32_t value = 0u;
    const char* begin = text.data();
    const char* end = begin + text.size();
    const auto [ptr, ec] = std::from_chars(begin, end, value, 10);
    if (ec != std::errc{} || ptr != end)
        return false;

    if (value < min_value || value > max_value)
        return false;

    out_value = value;
    return true;
}

bool parse_clamped_u32(std::string_view text, uint32_t min_value, uint32_t max_value,
                       uint32_t& out_value) noexcept
{
    uint32_t value = 0u;
    const char* const end = text.data() + text.size();
    const auto [ptr, ec] = std::from_chars(text.data(), end, value);
    if (ptr != end || ec == std::errc::invalid_argument)
        return false;
    out_value = ec == std::errc::result_out_of_range
        ? max_value : std::clamp(value, min_value, max_value);
    return true;
}

bool parse_bool(std::string_view text, bool& out_value)
{
    const std::string lower = to_ascii_lower(text);
    if (lower == "true" || lower == "1") {
        out_value = true;
        return true;
    }
    if (lower == "false" || lower == "0") {
        out_value = false;
        return true;
    }
    return false;
}

bool parse_log_level(std::string_view text, vise_log_level_t& out_level)
{
    const std::string lower = to_ascii_lower(text);
    if (lower == "trace") {
        out_level = VISE_LOG_TRACE;
        return true;
    }
    if (lower == "debug") {
        out_level = VISE_LOG_DEBUG;
        return true;
    }
    if (lower == "info") {
        out_level = VISE_LOG_INFO;
        return true;
    }
    if (lower == "warn") {
        out_level = VISE_LOG_WARN;
        return true;
    }
    if (lower == "error") {
        out_level = VISE_LOG_ERROR;
        return true;
    }
    return false;
}

bool is_safe_relative_subdir(std::string_view value)
{
    if (value.empty())
        return false;

    for (char ch : value) {
        const auto byte = static_cast<unsigned char>(ch);
        if (byte < 0x20u || byte == 0x7Fu)
            return false;
        if (ch == ':')
            return false;
    }

    if (value.front() == '/' || value.front() == '\\')
        return false;

    std::size_t start = 0u;
    while (start <= value.size()) {
        std::size_t end = value.find_first_of("/\\", start);
        if (end == std::string_view::npos)
            end = value.size();

        const std::string_view segment = value.substr(start, end - start);
        if (segment == "..")
            return false;

        if (end == value.size())
            break;
        start = end + 1u;
    }

    const std::filesystem::path parsed(to_u8string(value));
    if (parsed.empty() || parsed.is_absolute() || parsed.has_root_name() ||
        parsed.has_root_directory()) {
        return false;
    }

    for (const auto& part : parsed) {
        if (part == "..")
            return false;
    }

    return true;
}

CoreConfigResult make_error(std::size_t line_number, std::string_view message)
{
    CoreConfigResult result{};
    result.ok = false;
    result.file_found = false;
    result.config = CoreConfig{};
    result.error = "line " + std::to_string(line_number) + ": " + std::string(message);
    return result;
}

} // namespace

std::string_view strip_config_comment(std::string_view line) noexcept
{
    const std::size_t comment = line.find_first_of("#;");
    const std::size_t eq = line.find('=');
    // `#` and `;` are ordinary characters inside a "quoted value". The closing
    // quote is the first one followed only by blanks, a comment, or nothing.
    if (comment != std::string_view::npos && eq < comment) {
        const std::size_t open = line.find_first_not_of(" \t\r", eq + 1u);
        if (open != std::string_view::npos && line[open] == '"') {
            for (std::size_t close = line.find('"', open + 1u); close != std::string_view::npos;
                 close = line.find('"', close + 1u)) {
                const std::size_t next = line.find_first_not_of(" \t\r", close + 1u);
                if (next == std::string_view::npos || line[next] == '#' || line[next] == ';')
                    return trim_ascii(line.substr(0u, close + 1u));
            }
        }
    }
    return trim_ascii(line.substr(0u, comment));
}

CoreConfigResult parse_core_config(std::string_view ini_text)
{
    if (ini_text.size() > max_config_file_bytes) {
        CoreConfigResult result{};
        result.ok = false;
        result.file_found = false;
        result.error = "config text exceeds maximum allowed size";
        return result;
    }

    if (ini_text.find('\0') != std::string_view::npos)
        return make_error(1u, "unexpected NUL byte in config");

    // Strip optional UTF-8 BOM.
    if (ini_text.size() >= 3u &&
        static_cast<unsigned char>(ini_text[0]) == 0xEFu &&
        static_cast<unsigned char>(ini_text[1]) == 0xBBu &&
        static_cast<unsigned char>(ini_text[2]) == 0xBFu) {
        ini_text.remove_prefix(3u);
    }

    enum class Section {
        vise,
        luau,
        dev_bridge,
        tracer,
    };

    CoreConfig parsed{};
    Section active_section = Section::vise;
    std::size_t offset = 0u;
    std::size_t line_number = 0u;
    // A bad `key = value` line is skipped, not fatal: one typo must not reset the rest.
    std::string skipped;
    const auto note = [&skipped](std::size_t line, const std::string& message) {
        if (skipped.size() < 1024u)
            skipped += (skipped.empty() ? "line " : "; line ") + std::to_string(line) + ": " + message;
    };

    while (offset <= ini_text.size()) {
        ++line_number;

        std::size_t newline = ini_text.find('\n', offset);
        std::string_view raw_line;
        const bool at_end = (newline == std::string_view::npos);
        if (at_end) {
            raw_line = ini_text.substr(offset);
            offset = ini_text.size() + 1u;
        } else {
            raw_line = ini_text.substr(offset, newline - offset);
            offset = newline + 1u;
        }

        const std::string_view line = strip_config_comment(raw_line);
        if (line.empty())
            continue;

        if (line.front() == '[') {
            if (line.back() != ']' || line.size() < 2u)
                return make_error(line_number, "malformed section header");

            const std::string_view section = trim_ascii(line.substr(1u, line.size() - 2u));
            const std::string section_name = to_ascii_lower(section);
            // `[luau]` is the Luau plugin's section; the plugin parses it and the
            // core ignores its keys.
            if (section_name == "vise")
                active_section = Section::vise;
            else if (section_name == "luau")
                active_section = Section::luau;
            else if (section_name == "dev_bridge")
                active_section = Section::dev_bridge;
            // core_dll reads `[tracer]` itself (exact spelling). Other readers of the
            // same file (Linux preload, DX12 overlay) must not reject it.
            else if (line == "[tracer]")
                active_section = Section::tracer;
            else
                return make_error(line_number, "unsupported section '[" + std::string(section) + "]'");
            continue;
        }

        if (active_section == Section::tracer)
            continue;

        const std::size_t eq_pos = line.find('=');
        if (eq_pos == std::string_view::npos) {
            note(line_number, "expected 'key = value'");
            continue;
        }

        const std::string_view raw_key = trim_ascii(line.substr(0u, eq_pos));
        const std::string_view value = trim_ascii(line.substr(eq_pos + 1u));
        if (raw_key.empty()) {
            note(line_number, "empty key name");
            continue;
        }

        if (active_section == Section::luau) {
            if (value.empty())
                note(line_number, "empty value for key '" + std::string(raw_key) + "'");
            continue;
        }

        const std::string key = to_ascii_lower(raw_key);
        if (active_section == Section::dev_bridge) {
            if (key == "token") {
                const std::string_view unquoted = unquote_ascii(value);
                if (!is_valid_dev_bridge_token(unquoted)) {
                    note(line_number, "dev_bridge token contains control characters or exceeds 512 bytes"
                                      "; the bridge stays off without a valid token");
                    parsed.dev_bridge_token_rejected = true;
                    continue;
                }
                parsed.dev_bridge_token.assign(unquoted.data(), unquoted.size());
                continue;
            }
            if (value.empty()) {
                note(line_number, "empty value for key '" + std::string(raw_key) + "'");
                continue;
            }
            if (key == "enabled") {
                bool enabled = false;
                if (!parse_bool(value, enabled)) {
                    note(line_number, "dev_bridge enabled must be true, false, 1, or 0");
                    continue;
                }
                parsed.dev_bridge_enabled = enabled;
            } else if (key == "port") {
                uint32_t port = 0u;
                if (!parse_u32_in_range(value, 1u, 65535u, port)) {
                    note(line_number, "dev_bridge port must be an integer in [1, 65535]");
                    continue;
                }
                parsed.dev_bridge_port = static_cast<uint16_t>(port);
            } else if (key == "bind" || key == "host") {
                const std::string_view bind_addr = unquote_ascii(value);
                if (bind_addr != "127.0.0.1") {
                    note(line_number, "dev_bridge only allows loopback bind address 127.0.0.1");
                    continue;
                }
            } else {
                note(line_number, "unknown key '" + std::string(raw_key) + "' in [dev_bridge]");
            }
            continue;
        }

        if (value.empty()) {
            note(line_number, "empty value for key '" + std::string(raw_key) + "'");
            continue;
        }
        if (key == "tick_hz") {
            uint32_t hz = 0u;
            if (!parse_u32_in_range(value, min_tick_hz, max_tick_hz, hz)) {
                note(line_number, "tick_hz must be an integer in [1, 240]");
                continue;
            }
            parsed.tick_hz = hz;
        } else if (key == "game_tick") {
            const std::string mode = to_ascii_lower(value);
            if (mode == "frame")
                parsed.game_tick = GameTick::frame;
            else if (mode == "fixed")
                parsed.game_tick = GameTick::fixed;
            else
                note(line_number, "game_tick must be frame or fixed");
        } else if (key == "poll_interval_ms") {
            uint32_t ms = 0u;
            if (!parse_u32_in_range(value, min_poll_interval_ms, max_poll_interval_ms, ms)) {
                note(line_number, "poll_interval_ms must be an integer in [5, 1000]");
                continue;
            }
            parsed.poll_interval_ms = ms;
        } else if (key == "log_level") {
            vise_log_level_t level = VISE_LOG_INFO;
            if (!parse_log_level(value, level)) {
                note(line_number, "log_level must be one of trace, debug, info, warn, error");
                continue;
            }
            parsed.min_log_level = level;
        } else if (key == "enable_luau_watch") {
            bool enabled = true;
            if (!parse_bool(value, enabled)) {
                note(line_number, "enable_luau_watch must be true, false, 1, or 0");
                continue;
            }
            parsed.enable_luau_watch = enabled;
        } else if (key == "enable_plugin_watch") {
            if (!parse_bool(value, parsed.enable_plugin_watch)) {
                note(line_number, "enable_plugin_watch must be true, false, 1, or 0");
                continue;
            }
        } else if (key == "enable_overlay" || key == "overlay_enabled") {
            bool enabled = false;
            if (!parse_bool(value, enabled)) {
                note(line_number, key + " must be true, false, 1, or 0");
                continue;
            }
            parsed.enable_overlay = enabled;
        } else if (key == "overlay_defer_until_ready") {
            bool defer = true;
            if (!parse_bool(value, defer)) {
                note(line_number, "overlay_defer_until_ready must be true, false, 1, or 0");
                continue;
            }
            parsed.overlay_defer_until_ready = defer;
        } else if (key == "overlay_init_delay_ms") {
            uint32_t delay_ms = 0u;
            if (!parse_u32_in_range(value, overlay_init_delay_min_ms, overlay_init_delay_max_ms,
                                    delay_ms)) {
                note(line_number, "overlay_init_delay_ms must be an integer in [0, 120000]");
                continue;
            }
            parsed.overlay_init_delay_ms = delay_ms;
        } else if (key == "frame_gen_compat") {
            FrameGenCompatMode mode = FrameGenCompatMode::automatic;
            if (!frame_gen_compat_from_text(value, mode)) {
                note(line_number, "frame_gen_compat must be auto, safe, or off");
                continue;
            }
            parsed.frame_gen_compat = mode;
        } else if (key == "game_input_fallback") {
            GameInputFallbackMode mode = GameInputFallbackMode::automatic;
            if (!game_input_fallback_from_text(value, mode)) {
                note(line_number, "game_input_fallback must be auto, on, or off");
                continue;
            }
            parsed.game_input_fallback = mode;
        } else if (key == "enable_save_blob") {
            bool enabled = true;
            if (!parse_bool(value, enabled)) {
                note(line_number, "enable_save_blob must be true, false, 1, or 0");
                continue;
            }
            parsed.enable_save_blob = enabled;
        } else if (key == "stop_game_watchdog") {
            bool enabled = false;
            if (!parse_bool(value, enabled)) {
                note(line_number, "stop_game_watchdog must be true, false, 1, or 0");
                continue;
            }
            parsed.stop_game_watchdog = enabled;
        } else if (key == "hide_cursor") {
            bool enabled = false;
            if (!parse_bool(value, enabled)) {
                note(line_number, "hide_cursor must be true, false, 1, or 0");
                continue;
            }
            parsed.hide_cursor = enabled;
        } else if (key == "auto_skip_intro") {
            bool enabled = false;
            if (!parse_bool(value, enabled)) {
                note(line_number, "auto_skip_intro must be true, false, 1, or 0");
                continue;
            }
            parsed.auto_skip_intro = enabled;
        } else if (key == "skip_intro_videos") {
            bool enabled = false;
            if (!parse_bool(value, enabled)) {
                note(line_number, "skip_intro_videos must be true, false, 1, or 0");
                continue;
            }
            parsed.skip_intro_videos = enabled;
        } else if (key == "update_reminder" || key == "check_updates") {
            bool enabled = true;
            if (!parse_bool(value, enabled)) {
                note(line_number, key + " must be true, false, 1, or 0");
                continue;
            }
            parsed.update_reminder = enabled;
        } else if (key == "game_ui_phone") {
            bool enabled = true;
            if (!parse_bool(value, enabled)) {
                note(line_number, "game_ui_phone must be true, false, 1, or 0");
                continue;
            }
            parsed.game_ui_phone = enabled;
        } else if (key == "game_ui_text") {
            bool enabled = true;
            if (!parse_bool(value, enabled)) {
                note(line_number, "game_ui_text must be true, false, 1, or 0");
                continue;
            }
            parsed.game_ui_text = enabled;
        } else if (key == "pause_plugins_submenu") {
            bool enabled = true;
            if (!parse_bool(value, enabled)) {
                note(line_number, "pause_plugins_submenu must be true, false, 1, or 0");
                continue;
            }
            parsed.pause_plugins_submenu = enabled;
        } else if (key == "text_label_max_overrides") {
            if (!parse_clamped_u32(value, text_label_min_overrides, text_label_max_overrides_upper,
                                   parsed.text_label_max_overrides))
                note(line_number, "text_label_max_overrides must be an unsigned integer");
        } else if (key == "text_label_store_kib") {
            if (!parse_clamped_u32(value, text_label_min_store_kib, text_label_max_store_kib,
                                   parsed.text_label_store_kib))
                note(line_number, "text_label_store_kib must be an unsigned integer");
        } else if (key == "profiles_dir") {
            if (!is_safe_relative_subdir(value)) {
                note(line_number, "profiles_dir must be a safe relative subdirectory");
                continue;
            }
            parsed.profiles_dir.assign(value.data(), value.size());
        } else if (key == "plugins_dir") {
            if (!is_safe_relative_subdir(value)) {
                note(line_number, "plugins_dir must be a safe relative subdirectory");
                continue;
            }
            parsed.plugins_dir.assign(value.data(), value.size());
        } else if (key == "scripts_dir") {
            if (!is_safe_relative_subdir(value)) {
                note(line_number, "scripts_dir must be a safe relative subdirectory");
                continue;
            }
            parsed.scripts_dir.assign(value.data(), value.size());
        } else if (key == "max_scripts" || key == "max_source_bytes" || key == "max_storage_bytes" ||
                   key == "max_memory_bytes") {
            // Luau plugin limits, validated by that plugin's own parser.
            continue;
        } else {
            note(line_number, "unknown key '" + std::string(raw_key) + "'");
            continue;
        }
    }

    CoreConfigResult result{};
    result.ok = skipped.empty();
    result.file_found = false;
    result.config = std::move(parsed);
    result.error = std::move(skipped);
    return result;
}

CoreConfigResult load_core_config_file(const std::filesystem::path& path)
{
    CoreConfigResult result{};

    std::error_code ec;
    const auto status = std::filesystem::status(path, ec);
    if (!ec && status.type() == std::filesystem::file_type::not_found) {
        result.ok = true;
        result.file_found = false;
        return result;
    }
    if (ec) {
        if (ec == std::errc::no_such_file_or_directory) {
            result.ok = true;
            result.file_found = false;
            return result;
        }
        result.ok = false;
        result.file_found = false;
        result.error = "failed to inspect config file: " + ec.message();
        return result;
    }

    if (!std::filesystem::is_regular_file(status)) {
        result.ok = false;
        result.file_found = true;
        result.error = "config path is not a regular file";
        return result;
    }

    std::ifstream input(path, std::ios::binary);
    if (!input) {
        result.ok = false;
        result.file_found = true;
        result.error = "failed to open config file";
        return result;
    }

    std::string contents;
    char buffer[4096];
    while (input) {
        input.read(buffer, sizeof(buffer));
        const std::streamsize got = input.gcount();
        if (got > 0) {
            if (contents.size() + static_cast<std::size_t>(got) > max_config_file_bytes) {
                result.ok = false;
                result.file_found = true;
                result.error = "config file exceeds maximum allowed size";
                return result;
            }
            contents.append(buffer, static_cast<std::size_t>(got));
        }
    }
    if (input.bad()) {
        result.ok = false;
        result.file_found = true;
        result.error = "failed to read config file";
        return result;
    }

    result = parse_core_config(contents);
    result.file_found = true;
    return result;
}

void apply_dev_bridge_env_overrides(CoreConfig& config)
{
    std::string raw;
    if (read_env_var("VISE_DEV_BRIDGE", raw)) {
        const std::string_view trimmed = trim_ascii(raw);
        bool enabled = false;
        if (parse_bool(trimmed, enabled))
            config.dev_bridge_enabled = enabled;
    }
    if (read_env_var("VISE_DEV_BRIDGE_PORT", raw)) {
        const std::string_view trimmed = trim_ascii(raw);
        uint32_t port = 0u;
        if (parse_u32_in_range(trimmed, 1u, 65535u, port))
            config.dev_bridge_port = static_cast<uint16_t>(port);
    }
    if (read_env_var("VISE_DEV_BRIDGE_TOKEN", raw)) {
        const std::string_view trimmed = trim_ascii(raw);
        if (is_valid_dev_bridge_token(trimmed))
            config.dev_bridge_token.assign(trimmed.data(), trimmed.size());
    }
    // An empty token means "no authentication", so a refused one must not become that.
    if (config.dev_bridge_token_rejected && config.dev_bridge_token.empty())
        config.dev_bridge_enabled = false;
}

} // namespace vise::core
