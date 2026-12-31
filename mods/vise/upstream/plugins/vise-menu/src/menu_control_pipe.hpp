#pragma once

// Opt-in local control pipe for vise-menu (Issue #219: Stream Deck / macro pads).
//
// Security model:
//   * Strictly disabled by default (`MenuSettings::control_pipe_enabled = false`).
//   * Local Windows Named Pipe (`\\.\pipe\VISE-Menu-Control`) only — zero TCP ports.
//   * Enforces `PIPE_REJECT_REMOTE_CLIENTS`, `FILE_FLAG_FIRST_PIPE_INSTANCE`, and a
//     protected current-user-only DACL built via runtime-loaded `advapi32.dll`
//     (fail-closed if the DACL cannot be built; zero static `advapi32.lib` import).
//   * Bounded line-delimited JSON protocol (`kMaxPipeRequestBytes = 4096`).
//   * Non-blocking tick handoff via `ControlPipeDispatcher` (single atomic idle check
//     on the menu/overlay tick; zero frame stalls; graceful teardown on unload).
//
// Everything above the Win32 server class is pure portable C++20 so unit tests run on
// both Windows and Linux/macOS.

#include "menu_settings.hpp"
#include "row_key_bindings.hpp"

#include <algorithm>
#include <atomic>
#include <chrono>
#include <cctype>
#include <cmath>
#include <condition_variable>
#include <cstddef>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <deque>
#include <functional>
#include <memory>
#include <mutex>
#include <optional>
#include <string>
#include <string_view>
#include <thread>
#include <utility>
#include <vector>

namespace vise_menu {

class MenuUi;
class Trainer;
struct HudState;

inline constexpr int kControlPipeProtocolVersion = 1;
inline constexpr std::string_view kControlPipeNameUtf8 = R"(\\.\pipe\VISE-Menu-Control)";
inline constexpr std::wstring_view kControlPipeNameW = L"\\\\.\\pipe\\VISE-Menu-Control";
inline constexpr std::size_t kMaxPipeRequestBytes = 4096u;
inline constexpr std::size_t kMaxPipeResponseBytes = 256u * 1024u;
inline constexpr std::size_t kMaxPipePendingRequests = 16u;
inline constexpr std::size_t kDefaultListRowsLimit = 200u;
inline constexpr std::size_t kMaxListRowsLimit = 500u;
inline constexpr std::size_t kMaxListRowsOffset = 100000u;
inline constexpr int kControlPipeMaxJsonDepth = 16;

enum class ControlPipeCmd : std::uint8_t {
    None = 0,
    Ping,
    Status,
    ListRows,
    ListBinds,
    Invoke,
    Toggle,
};

[[nodiscard]] inline constexpr std::string_view control_pipe_cmd_name(ControlPipeCmd cmd) noexcept {
    switch (cmd) {
        case ControlPipeCmd::Ping:      return "ping";
        case ControlPipeCmd::Status:    return "status";
        case ControlPipeCmd::ListRows:  return "list_rows";
        case ControlPipeCmd::ListBinds: return "list_binds";
        case ControlPipeCmd::Invoke:    return "invoke";
        case ControlPipeCmd::Toggle:    return "toggle";
        case ControlPipeCmd::None:
        default:                        return "unknown";
    }
}

struct ControlPipeRequest {
    ControlPipeCmd cmd = ControlPipeCmd::None;
    std::string row_id;               // invoke (required), toggle/status (optional)
    std::string page;                 // list_rows (optional; empty = curated core + extensions)
    std::optional<bool> value;        // toggle (optional explicit target state)
    bool bindable_only = false;       // list_rows (optional)
    std::size_t limit = kDefaultListRowsLimit;
    std::size_t offset = 0u;
};

struct ControlPipeRowEntry {
    std::string id;
    std::string page;
    std::string label;
    std::string kind;
    bool bindable = false;
    std::optional<bool> bool_value;
    std::optional<int> int_value;
    std::optional<int> int_min;
    std::optional<int> int_max;
    std::optional<float> float_value;
    std::optional<float> float_min;
    std::optional<float> float_max;
    std::optional<int> choice_index;
    std::string choice_label;
    std::string target_menu;
    std::string hotkey;
};

struct ControlPipeStatusSnapshot {
    std::string pipe_name;
    bool pipe_enabled = false;
    bool menu_open = false;
    std::string current_page;
    bool natives_ready = false;
    bool binds_enabled = false;
    std::size_t bind_count = 0u;
    bool god_mode = false;
    bool never_wanted = false;
    int wanted_level = 0;
    bool in_vehicle = false;
    bool noclip = false;
    bool freecam = false;
    std::optional<ControlPipeRowEntry> queried_row;
};

namespace control_pipe_detail {

inline void skip_json_ws(std::string_view s, std::size_t& pos) noexcept {
    while (pos < s.size()) {
        const char c = s[pos];
        if (c == ' ' || c == '\t' || c == '\r' || c == '\n') {
            ++pos;
        } else {
            break;
        }
    }
}

[[nodiscard]] inline bool parse_hex4_u16(std::string_view s, std::size_t pos, std::uint32_t& out) noexcept {
    if (pos + 4u > s.size()) {
        return false;
    }
    std::uint32_t val = 0u;
    for (std::size_t i = 0u; i < 4u; ++i) {
        const char hc = s[pos + i];
        std::uint32_t d = 0u;
        if (hc >= '0' && hc <= '9') {
            d = static_cast<std::uint32_t>(hc - '0');
        } else if (hc >= 'a' && hc <= 'f') {
            d = static_cast<std::uint32_t>(10 + (hc - 'a'));
        } else if (hc >= 'A' && hc <= 'F') {
            d = static_cast<std::uint32_t>(10 + (hc - 'A'));
        } else {
            return false;
        }
        val = (val << 4u) | d;
    }
    out = val;
    return true;
}

inline void append_utf8_cp(std::string& dst, std::uint32_t cp) {
    if (cp <= 0x7Fu) {
        dst.push_back(static_cast<char>(cp));
    } else if (cp <= 0x7FFu) {
        dst.push_back(static_cast<char>(0xC0u | (cp >> 6u)));
        dst.push_back(static_cast<char>(0x80u | (cp & 0x3Fu)));
    } else if (cp <= 0xFFFFu) {
        dst.push_back(static_cast<char>(0xE0u | (cp >> 12u)));
        dst.push_back(static_cast<char>(0x80u | ((cp >> 6u) & 0x3Fu)));
        dst.push_back(static_cast<char>(0x80u | (cp & 0x3Fu)));
    } else if (cp <= 0x10FFFFu) {
        dst.push_back(static_cast<char>(0xF0u | (cp >> 18u)));
        dst.push_back(static_cast<char>(0x80u | ((cp >> 12u) & 0x3Fu)));
        dst.push_back(static_cast<char>(0x80u | ((cp >> 6u) & 0x3Fu)));
        dst.push_back(static_cast<char>(0x80u | (cp & 0x3Fu)));
    }
}

// Decodes one RFC 8259 JSON string literal at s[pos] == '"', advancing `pos` past
// the closing quote. When `out` is non-null, writes decoded UTF-8 into `*out`.
// Rejects control characters (< 0x20, 0x7F) both raw and via \u00XX, and lone surrogates.
[[nodiscard]] inline bool decode_control_pipe_json_string(std::string_view s,
                                                          std::size_t& pos,
                                                          std::string* out) {
    if (pos >= s.size() || s[pos] != '"') {
        return false;
    }
    ++pos;
    std::string decoded;
    while (pos < s.size()) {
        const unsigned char c = static_cast<unsigned char>(s[pos++]);
        if (c == '"') {
            if (out != nullptr) {
                *out = std::move(decoded);
            }
            return true;
        }
        if (c < 0x20u || c == 0x7Fu) {
            return false;
        }
        if (c == '\\') {
            if (pos >= s.size()) {
                return false;
            }
            const char esc = s[pos++];
            switch (esc) {
                case '"':  if (out) decoded.push_back('"');  break;
                case '\\': if (out) decoded.push_back('\\'); break;
                case '/':  if (out) decoded.push_back('/');  break;
                case 'b':  if (out) decoded.push_back('\b'); break;
                case 'f':  if (out) decoded.push_back('\f'); break;
                case 'n':  if (out) decoded.push_back('\n'); break;
                case 'r':  if (out) decoded.push_back('\r'); break;
                case 't':  if (out) decoded.push_back('\t'); break;
                case 'u': {
                    std::uint32_t u1 = 0u;
                    if (!parse_hex4_u16(s, pos, u1)) {
                        return false;
                    }
                    pos += 4u;
                    std::uint32_t cp = u1;
                    if (u1 >= 0xD800u && u1 <= 0xDBFFu) {
                        if (pos + 6u > s.size() || s[pos] != '\\' || s[pos + 1u] != 'u') {
                            return false;
                        }
                        std::uint32_t u2 = 0u;
                        if (!parse_hex4_u16(s, pos + 2u, u2) || u2 < 0xDC00u || u2 > 0xDFFFu) {
                            return false;
                        }
                        pos += 6u;
                        cp = 0x10000u + (((u1 - 0xD800u) << 10u) | (u2 - 0xDC00u));
                    } else if (u1 >= 0xDC00u && u1 <= 0xDFFFu) {
                        return false; // Lone low surrogate.
                    }
                    if (cp < 0x20u || cp == 0x7Fu) {
                        return false; // Reject control-character smuggling via \u00XX.
                    }
                    if (out) {
                        append_utf8_cp(decoded, cp);
                    }
                    break;
                }
                default:
                    return false;
            }
        } else if (out) {
            decoded.push_back(static_cast<char>(c));
        }
    }
    return false;
}

[[nodiscard]] inline bool validate_json_string(std::string_view s, std::size_t& pos) noexcept {
    try {
        return decode_control_pipe_json_string(s, pos, nullptr);
    } catch (...) {
        return false;
    }
}

[[nodiscard]] inline bool validate_json_number(std::string_view s, std::size_t& pos) noexcept {
    if (pos >= s.size()) {
        return false;
    }
    if (s[pos] == '-') {
        ++pos;
        if (pos >= s.size()) {
            return false;
        }
    }
    if (s[pos] == '0') {
        ++pos;
        if (pos < s.size() && s[pos] >= '0' && s[pos] <= '9') {
            return false; // No leading zeros in RFC 8259.
        }
    } else if (s[pos] >= '1' && s[pos] <= '9') {
        while (pos < s.size() && s[pos] >= '0' && s[pos] <= '9') {
            ++pos;
        }
    } else {
        return false;
    }
    if (pos < s.size() && s[pos] == '.') {
        ++pos;
        if (pos >= s.size() || s[pos] < '0' || s[pos] > '9') {
            return false;
        }
        while (pos < s.size() && s[pos] >= '0' && s[pos] <= '9') {
            ++pos;
        }
    }
    if (pos < s.size() && (s[pos] == 'e' || s[pos] == 'E')) {
        ++pos;
        if (pos < s.size() && (s[pos] == '+' || s[pos] == '-')) {
            ++pos;
        }
        if (pos >= s.size() || s[pos] < '0' || s[pos] > '9') {
            return false;
        }
        while (pos < s.size() && s[pos] >= '0' && s[pos] <= '9') {
            ++pos;
        }
    }
    return true;
}

[[nodiscard]] inline bool validate_json_value(std::string_view s, std::size_t& pos, int depth) noexcept;

[[nodiscard]] inline bool validate_json_array(std::string_view s, std::size_t& pos, int depth) noexcept {
    if (depth > kControlPipeMaxJsonDepth || pos >= s.size() || s[pos] != '[') {
        return false;
    }
    ++pos;
    skip_json_ws(s, pos);
    if (pos < s.size() && s[pos] == ']') {
        ++pos;
        return true;
    }
    for (;;) {
        if (!validate_json_value(s, pos, depth + 1)) {
            return false;
        }
        skip_json_ws(s, pos);
        if (pos >= s.size()) {
            return false;
        }
        if (s[pos] == ']') {
            ++pos;
            return true;
        }
        if (s[pos] != ',') {
            return false;
        }
        ++pos;
        skip_json_ws(s, pos);
    }
}

[[nodiscard]] inline bool validate_json_object(std::string_view s, std::size_t& pos, int depth) noexcept {
    if (depth > kControlPipeMaxJsonDepth || pos >= s.size() || s[pos] != '{') {
        return false;
    }
    ++pos;
    skip_json_ws(s, pos);
    if (pos < s.size() && s[pos] == '}') {
        ++pos;
        return true;
    }
    for (;;) {
        if (!validate_json_string(s, pos)) {
            return false;
        }
        skip_json_ws(s, pos);
        if (pos >= s.size() || s[pos] != ':') {
            return false;
        }
        ++pos;
        skip_json_ws(s, pos);
        if (!validate_json_value(s, pos, depth + 1)) {
            return false;
        }
        skip_json_ws(s, pos);
        if (pos >= s.size()) {
            return false;
        }
        if (s[pos] == '}') {
            ++pos;
            return true;
        }
        if (s[pos] != ',') {
            return false;
        }
        ++pos;
        skip_json_ws(s, pos);
    }
}

[[nodiscard]] inline bool validate_json_value(std::string_view s, std::size_t& pos, int depth) noexcept {
    if (depth > kControlPipeMaxJsonDepth || pos >= s.size()) {
        return false;
    }
    const char c = s[pos];
    if (c == '"') {
        return validate_json_string(s, pos);
    }
    if (c == '{') {
        return validate_json_object(s, pos, depth);
    }
    if (c == '[') {
        return validate_json_array(s, pos, depth);
    }
    if (c == '-' || (c >= '0' && c <= '9')) {
        return validate_json_number(s, pos);
    }
    if (s.substr(pos, 4u) == "true") {
        pos += 4u;
        return true;
    }
    if (s.substr(pos, 5u) == "false") {
        pos += 5u;
        return true;
    }
    if (s.substr(pos, 4u) == "null") {
        pos += 4u;
        return true;
    }
    return false;
}

[[nodiscard]] inline bool validate_strict_json_object(std::string_view obj) noexcept {
    std::size_t pos = 0u;
    if (!validate_json_object(obj, pos, 0)) {
        return false;
    }
    skip_json_ws(obj, pos);
    return pos == obj.size();
}

// Strict boolean check (rejects numeric/string values).
[[nodiscard]] inline bool parse_strict_bool_member(std::string_view obj,
                                                   std::string_view key,
                                                   bool& found,
                                                   bool& out) noexcept {
    found = false;
    const std::size_t vpos = menu_settings_detail::find_member_value_pos(obj, key);
    if (vpos == std::string_view::npos) {
        return true;
    }
    found = true;
    if (obj.substr(vpos, 4u) == "true" &&
        (vpos + 4u >= obj.size() || menu_settings_detail::is_json_value_delim(obj[vpos + 4u]))) {
        out = true;
        return true;
    }
    if (obj.substr(vpos, 5u) == "false" &&
        (vpos + 5u >= obj.size() || menu_settings_detail::is_json_value_delim(obj[vpos + 5u]))) {
        out = false;
        return true;
    }
    return false;
}

// Strict string check (when key is present, value must be a JSON string).
[[nodiscard]] inline bool parse_strict_string_member(std::string_view obj,
                                                     std::string_view key,
                                                     bool& found,
                                                     std::string& out) {
    found = false;
    std::size_t vpos = menu_settings_detail::find_member_value_pos(obj, key);
    if (vpos == std::string_view::npos) {
        return true;
    }
    found = true;
    if (vpos >= obj.size() || obj[vpos] != '"') {
        return false;
    }
    return decode_control_pipe_json_string(obj, vpos, &out);
}

// Strict non-negative integer check (rejects floats, negative values, strings, overflow).
[[nodiscard]] inline bool parse_strict_size_member(std::string_view obj,
                                                   std::string_view key,
                                                   bool& found,
                                                   std::size_t& out) noexcept {
    found = false;
    const std::size_t vpos = menu_settings_detail::find_member_value_pos(obj, key);
    if (vpos == std::string_view::npos) {
        return true;
    }
    found = true;
    if (vpos >= obj.size() || obj[vpos] < '0' || obj[vpos] > '9') {
        return false;
    }
    std::size_t p = vpos;
    std::uint64_t val = 0u;
    while (p < obj.size() && obj[p] >= '0' && obj[p] <= '9') {
        const std::uint64_t digit = static_cast<std::uint64_t>(obj[p] - '0');
        if (val > (1000000u - digit) / 10u) {
            return false;
        }
        val = val * 10u + digit;
        ++p;
    }
    if (p < obj.size() && !menu_settings_detail::is_json_value_delim(obj[p])) {
        return false;
    }
    out = static_cast<std::size_t>(val);
    return true;
}

inline void append_json_string(std::string& dst, std::string_view s) {
    dst.push_back('"');
    dst += menu_settings_detail::escape_json(s);
    dst.push_back('"');
}

inline void append_json_float(std::string& dst, float v) {
    char buf[32]{};
    const double safe = std::isfinite(v) ? static_cast<double>(v) : 0.0;
    std::snprintf(buf, sizeof(buf), "%.3f", safe);
    dst += buf;
}

inline void append_row_entry_json(std::string& out, const ControlPipeRowEntry& r) {
    out += "{\"id\":";
    append_json_string(out, r.id);
    out += ",\"page\":";
    append_json_string(out, r.page);
    out += ",\"label\":";
    append_json_string(out, r.label);
    out += ",\"kind\":";
    append_json_string(out, r.kind);
    out += ",\"bindable\":";
    out += r.bindable ? "true" : "false";
    if (r.bool_value.has_value()) {
        out += ",\"value\":";
        out += *r.bool_value ? "true" : "false";
    } else if (r.int_value.has_value()) {
        out += ",\"value\":";
        out += std::to_string(*r.int_value);
        if (r.int_min.has_value() && r.int_max.has_value()) {
            out += ",\"min\":";
            out += std::to_string(*r.int_min);
            out += ",\"max\":";
            out += std::to_string(*r.int_max);
        }
    } else if (r.float_value.has_value()) {
        out += ",\"value\":";
        append_json_float(out, *r.float_value);
        if (r.float_min.has_value() && r.float_max.has_value()) {
            out += ",\"min\":";
            append_json_float(out, *r.float_min);
            out += ",\"max\":";
            append_json_float(out, *r.float_max);
        }
    }
    if (r.choice_index.has_value()) {
        out += ",\"choice_index\":";
        out += std::to_string(*r.choice_index);
    }
    if (!r.choice_label.empty()) {
        out += ",\"choice_label\":";
        append_json_string(out, r.choice_label);
    }
    if (!r.target_menu.empty()) {
        out += ",\"target_menu\":";
        append_json_string(out, r.target_menu);
    }
    if (!r.hotkey.empty()) {
        out += ",\"hotkey\":";
        append_json_string(out, r.hotkey);
    }
    out.push_back('}');
}

} // namespace control_pipe_detail

// Parses and strictly validates one line-delimited JSON control pipe request.
[[nodiscard]] inline bool parse_control_pipe_request(std::string_view raw_line,
                                                     ControlPipeRequest& out,
                                                     std::string& out_error) {
    out = ControlPipeRequest{};
    out_error.clear();

    if (raw_line.size() > kMaxPipeRequestBytes) {
        out_error = "request_too_large";
        return false;
    }
    for (char c : raw_line) {
        const auto uc = static_cast<unsigned char>(c);
        if (uc == 0x00u || uc == 0x7Fu || (uc < 0x20u && c != '\t' && c != '\r' && c != '\n')) {
            out_error = "malformed_json";
            return false;
        }
    }

    std::size_t start = 0u;
    while (start < raw_line.size() &&
           (raw_line[start] == ' ' || raw_line[start] == '\t' ||
            raw_line[start] == '\r' || raw_line[start] == '\n')) {
        ++start;
    }
    std::size_t end = raw_line.size();
    while (end > start &&
           (raw_line[end - 1u] == ' ' || raw_line[end - 1u] == '\t' ||
            raw_line[end - 1u] == '\r' || raw_line[end - 1u] == '\n')) {
        --end;
    }
    if (start >= end) {
        out_error = "empty_request";
        return false;
    }

    const std::string_view trimmed = raw_line.substr(start, end - start);
    if (!control_pipe_detail::validate_strict_json_object(trimmed)) {
        out_error = "malformed_json";
        return false;
    }

    bool cmd_found = false;
    std::string cmd_str;
    if (!control_pipe_detail::parse_strict_string_member(trimmed, "cmd", cmd_found, cmd_str) ||
        !cmd_found || cmd_str.empty()) {
        out_error = "missing_cmd";
        return false;
    }

    if (ascii_iequals(cmd_str, "ping")) {
        out.cmd = ControlPipeCmd::Ping;
    } else if (ascii_iequals(cmd_str, "status")) {
        out.cmd = ControlPipeCmd::Status;
    } else if (ascii_iequals(cmd_str, "list_rows")) {
        out.cmd = ControlPipeCmd::ListRows;
    } else if (ascii_iequals(cmd_str, "list_binds")) {
        out.cmd = ControlPipeCmd::ListBinds;
    } else if (ascii_iequals(cmd_str, "invoke")) {
        out.cmd = ControlPipeCmd::Invoke;
    } else if (ascii_iequals(cmd_str, "toggle")) {
        out.cmd = ControlPipeCmd::Toggle;
    } else {
        out_error = "unknown_command";
        return false;
    }

    bool has_row_id = false;
    std::string row_id;
    if (!control_pipe_detail::parse_strict_string_member(trimmed, "row_id", has_row_id, row_id)) {
        out_error = "invalid_row_id";
        return false;
    }
    if (has_row_id) {
        if (!is_valid_row_id(row_id)) {
            out_error = "invalid_row_id";
            return false;
        }
        out.row_id = std::move(row_id);
    }

    if (out.cmd == ControlPipeCmd::Invoke) {
        if (out.row_id.empty()) {
            out_error = "missing_row_id";
            return false;
        }
    }

    if (out.cmd == ControlPipeCmd::Toggle) {
        bool has_val = false;
        bool val = false;
        if (!control_pipe_detail::parse_strict_bool_member(trimmed, "value", has_val, val)) {
            out_error = "invalid_value";
            return false;
        }
        if (has_val) {
            out.value = val;
        }
    }

    if (out.cmd == ControlPipeCmd::ListRows) {
        bool has_page = false;
        std::string page;
        if (!control_pipe_detail::parse_strict_string_member(trimmed, "page", has_page, page)) {
            out_error = "invalid_page";
            return false;
        }
        if (has_page && !page.empty()) {
            if (!is_valid_row_page_id(page)) {
                out_error = "invalid_page";
                return false;
            }
            out.page = std::move(page);
        }

        bool has_bindable = false;
        bool bindable_only = false;
        if (!control_pipe_detail::parse_strict_bool_member(trimmed, "bindable_only", has_bindable, bindable_only)) {
            out_error = "invalid_bindable_only";
            return false;
        }
        if (has_bindable) {
            out.bindable_only = bindable_only;
        }

        bool has_limit = false;
        std::size_t limit = kDefaultListRowsLimit;
        if (!control_pipe_detail::parse_strict_size_member(trimmed, "limit", has_limit, limit)) {
            out_error = "invalid_limit";
            return false;
        }
        if (has_limit) {
            if (limit == 0u || limit > kMaxListRowsLimit) {
                out_error = "invalid_limit";
                return false;
            }
            out.limit = limit;
        }

        bool has_offset = false;
        std::size_t offset = 0u;
        if (!control_pipe_detail::parse_strict_size_member(trimmed, "offset", has_offset, offset)) {
            out_error = "invalid_offset";
            return false;
        }
        if (has_offset) {
            if (offset > kMaxListRowsOffset) {
                out_error = "invalid_offset";
                return false;
            }
            out.offset = offset;
        }
    }

    return true;
}

[[nodiscard]] inline std::string format_control_pipe_error(std::string_view error,
                                                           std::string_view cmd = {},
                                                           std::string_view row_id = {}) {
    std::string out = "{\"ok\":false";
    if (!cmd.empty()) {
        out += ",\"cmd\":";
        control_pipe_detail::append_json_string(out, cmd);
    }
    out += ",\"error\":";
    control_pipe_detail::append_json_string(out, error);
    if (!row_id.empty()) {
        out += ",\"row_id\":";
        control_pipe_detail::append_json_string(out, row_id);
    }
    out.push_back('}');
    return out;
}

[[nodiscard]] inline std::string format_control_pipe_ping() {
    return "{\"ok\":true,\"cmd\":\"ping\",\"protocol_version\":" +
           std::to_string(kControlPipeProtocolVersion) + ",\"plugin\":\"vise-menu\"}";
}

[[nodiscard]] inline std::string format_control_pipe_status(const ControlPipeStatusSnapshot& st) {
    std::string out = "{\"ok\":true,\"cmd\":\"status\",\"protocol_version\":";
    out += std::to_string(kControlPipeProtocolVersion);
    out += ",\"pipe\":";
    control_pipe_detail::append_json_string(out, st.pipe_name.empty() ? kControlPipeNameUtf8 : std::string_view(st.pipe_name));
    out += ",\"pipe_enabled\":";
    out += st.pipe_enabled ? "true" : "false";
    out += ",\"menu_open\":";
    out += st.menu_open ? "true" : "false";
    out += ",\"current_page\":";
    control_pipe_detail::append_json_string(out, st.current_page);
    out += ",\"natives_ready\":";
    out += st.natives_ready ? "true" : "false";
    out += ",\"binds_enabled\":";
    out += st.binds_enabled ? "true" : "false";
    out += ",\"bind_count\":";
    out += std::to_string(st.bind_count);
    out += ",\"god_mode\":";
    out += st.god_mode ? "true" : "false";
    out += ",\"never_wanted\":";
    out += st.never_wanted ? "true" : "false";
    out += ",\"wanted_level\":";
    out += std::to_string(st.wanted_level);
    out += ",\"in_vehicle\":";
    out += st.in_vehicle ? "true" : "false";
    out += ",\"noclip\":";
    out += st.noclip ? "true" : "false";
    out += ",\"freecam\":";
    out += st.freecam ? "true" : "false";
    if (st.queried_row.has_value()) {
        out += ",\"row\":";
        control_pipe_detail::append_row_entry_json(out, *st.queried_row);
    }
    out.push_back('}');
    return out;
}

[[nodiscard]] inline std::string format_control_pipe_list_binds(const RowKeyBindingSet& raw) {
    const RowKeyBindingSet clean = sanitize_row_key_bindings(raw);
    std::string out = "{\"ok\":true,\"cmd\":\"list_binds\",\"enabled\":";
    out += clean.enabled ? "true" : "false";
    out += ",\"binds\":[";
    for (std::size_t i = 0u; i < clean.items.size(); ++i) {
        const RowKeyBinding& b = clean.items[i];
        if (i > 0u) {
            out.push_back(',');
        }
        out += "{\"row_id\":";
        control_pipe_detail::append_json_string(out, b.row_id);
        out += ",\"key\":";
        control_pipe_detail::append_json_string(out, format_key_chord(b.chord));
        out += ",\"when\":";
        control_pipe_detail::append_json_string(out, bind_condition_token(b.condition));
        out += ",\"label\":";
        control_pipe_detail::append_json_string(out, b.label);
        out.push_back('}');
    }
    out += "]}";
    return out;
}

[[nodiscard]] inline std::string format_control_pipe_list_rows(
    const std::vector<ControlPipeRowEntry>& rows,
    const std::vector<std::string>& pages,
    std::size_t total_matching,
    std::size_t offset,
    bool truncated) {
    // Serialize `pages` first so the remaining budget for `rows` is exact and the
    // final JSON payload strictly obeys `kMaxPipeResponseBytes`.
    constexpr std::size_t kStaticEnvelopeReserve = 192u;
    constexpr std::size_t kMaxPagesJsonBytes = kMaxPipeResponseBytes / 4u;
    std::string pages_json;
    pages_json.reserve(std::min<std::size_t>(pages.size() * 24u, kMaxPagesJsonBytes));
    bool capped = truncated;
    for (std::size_t i = 0u; i < pages.size(); ++i) {
        std::string entry;
        if (!pages_json.empty()) {
            entry.push_back(',');
        }
        control_pipe_detail::append_json_string(entry, pages[i]);
        if (pages_json.size() + entry.size() > kMaxPagesJsonBytes) {
            capped = true;
            break;
        }
        pages_json += entry;
    }

    const std::size_t fixed_prefix = kStaticEnvelopeReserve + pages_json.size();
    const std::size_t rows_budget =
        (fixed_prefix < kMaxPipeResponseBytes) ? (kMaxPipeResponseBytes - fixed_prefix) : 0u;

    std::size_t emitted = 0u;
    std::string rows_json;
    rows_json.reserve(std::min<std::size_t>(rows.size() * 96u, rows_budget));
    for (const auto& r : rows) {
        std::string item;
        item.reserve(128u);
        if (emitted > 0u) {
            item.push_back(',');
        }
        control_pipe_detail::append_row_entry_json(item, r);
        if (rows_json.size() + item.size() > rows_budget) {
            capped = true;
            break;
        }
        rows_json += item;
        ++emitted;
    }

    std::string out;
    out.reserve(fixed_prefix + rows_json.size());
    out += "{\"ok\":true,\"cmd\":\"list_rows\",\"total\":";
    out += std::to_string(total_matching);
    out += ",\"offset\":";
    out += std::to_string(offset);
    out += ",\"count\":";
    out += std::to_string(emitted);
    out += ",\"truncated\":";
    out += capped ? "true" : "false";
    out += ",\"pages\":[";
    out += pages_json;
    out += "],\"rows\":[";
    out += rows_json;
    out += "]}";
    return out;
}

// ---------------------------------------------------------------------------
// Portable non-blocking tick handoff queue (pipe worker <-> menu/overlay tick)
// ---------------------------------------------------------------------------

inline constexpr std::chrono::milliseconds kControlPipeDefaultDispatchTimeout{1500};
inline constexpr std::chrono::milliseconds kControlPipeMultiPageDispatchTimeout{10000};

[[nodiscard]] inline std::chrono::milliseconds control_pipe_dispatch_timeout(
    const ControlPipeRequest& req) noexcept {
    if (req.cmd == ControlPipeCmd::ListRows &&
        (req.page.empty() || req.page == "all")) {
        return kControlPipeMultiPageDispatchTimeout;
    }
    return kControlPipeDefaultDispatchTimeout;
}

class ControlPipeDispatcher {
public:
    void reset() {
        std::lock_guard<std::mutex> lk(mutex_);
        shutting_down_ = false;
        pending_.clear();
        has_pending_.store(false, std::memory_order_release);
    }

    // Called from pipe worker thread: submits a parsed request and waits up to
    // `timeout` for the menu/overlay tick to process it. Never blocks the tick.
    [[nodiscard]] std::string submit_and_wait(
        ControlPipeRequest req,
        std::chrono::milliseconds timeout = std::chrono::milliseconds(1500)) {
        const std::string_view cmd_name = control_pipe_cmd_name(req.cmd);
        const std::string row_id_copy = req.row_id;

        auto slot = std::make_shared<PendingOp>();
        slot->request = std::move(req);
        {
            std::lock_guard<std::mutex> lk(mutex_);
            if (shutting_down_) {
                return format_control_pipe_error("shutting_down", cmd_name, row_id_copy);
            }
            if (pending_.size() >= kMaxPipePendingRequests) {
                return format_control_pipe_error("busy", cmd_name, row_id_copy);
            }
            pending_.push_back(slot);
            has_pending_.store(true, std::memory_order_release);
        }

        std::unique_lock<std::mutex> op_lk(slot->mutex);
        const bool completed = slot->cv.wait_for(op_lk, timeout, [&]() { return slot->done; });
        if (!completed) {
            slot->cancelled = true;
            op_lk.unlock();
            // Prune timed-out op if the tick has not popped it yet so it cannot
            // hold a queue slot against kMaxPipePendingRequests while paused.
            {
                std::lock_guard<std::mutex> lk(mutex_);
                const auto it = std::find(pending_.begin(), pending_.end(), slot);
                if (it != pending_.end()) {
                    pending_.erase(it);
                }
                has_pending_.store(!pending_.empty(), std::memory_order_release);
            }
            return format_control_pipe_error("timeout", cmd_name, row_id_copy);
        }
        return std::move(slot->response);
    }

    // Called on the menu/overlay tick. Fast-paths out with one atomic load when idle.
    template <class HandlerFn>
    std::size_t drain_pending(HandlerFn&& handler, std::size_t max_ops = 8u) {
        if (!has_pending_.load(std::memory_order_acquire)) {
            return 0u;
        }
        std::vector<std::shared_ptr<PendingOp>> batch;
        batch.reserve(max_ops);
        {
            std::lock_guard<std::mutex> lk(mutex_);
            while (!pending_.empty() && batch.size() < max_ops) {
                batch.push_back(std::move(pending_.front()));
                pending_.pop_front();
            }
            has_pending_.store(!pending_.empty(), std::memory_order_release);
        }
        std::size_t processed = 0u;
        for (auto& op : batch) {
            {
                std::lock_guard<std::mutex> op_lk(op->mutex);
                if (op->cancelled || op->done) {
                    continue;
                }
            }
            std::string reply;
            try {
                reply = handler(op->request);
            } catch (...) {
                reply = format_control_pipe_error("internal_error",
                                                  control_pipe_cmd_name(op->request.cmd),
                                                  op->request.row_id);
            }
            {
                std::lock_guard<std::mutex> op_lk(op->mutex);
                op->response = std::move(reply);
                op->done = true;
            }
            op->cv.notify_one();
            ++processed;
        }
        return processed;
    }

    void cancel_all() {
        std::deque<std::shared_ptr<PendingOp>> drained;
        {
            std::lock_guard<std::mutex> lk(mutex_);
            shutting_down_ = true;
            drained.swap(pending_);
            has_pending_.store(false, std::memory_order_release);
        }
        for (auto& op : drained) {
            {
                std::lock_guard<std::mutex> op_lk(op->mutex);
                if (!op->done) {
                    op->response = format_control_pipe_error("shutting_down",
                                                             control_pipe_cmd_name(op->request.cmd),
                                                             op->request.row_id);
                    op->done = true;
                }
            }
            op->cv.notify_one();
        }
    }

    [[nodiscard]] std::size_t pending_count() const {
        std::lock_guard<std::mutex> lk(mutex_);
        return pending_.size();
    }

private:
    struct PendingOp {
        ControlPipeRequest request{};
        std::mutex mutex;
        std::condition_variable cv;
        std::string response;
        bool done = false;
        bool cancelled = false;
    };

    mutable std::mutex mutex_;
    std::deque<std::shared_ptr<PendingOp>> pending_;
    std::atomic<bool> has_pending_{false};
    bool shutting_down_ = false;
};

// Executes a validated control pipe request on the menu/overlay thread against live MenuUi + Trainer.
// Defined in menu_control_pipe.cpp (built into vise-menu.asi and vise_menu_ui_tests).
[[nodiscard]] std::string execute_control_pipe_request(const ControlPipeRequest& req,
                                                       MenuUi& ui,
                                                       Trainer& trainer,
                                                       const HudState& hud,
                                                       bool pipe_enabled,
                                                       std::string_view pipe_name = kControlPipeNameUtf8);

#if defined(_WIN32) && !defined(PENGVIN_NATIVE)
// RAII wrapper for a Win32 SECURITY_DESCRIPTOR allocated by ConvertStringSecurityDescriptorToSecurityDescriptorW.
struct LocalPipeSecurityDescriptor {
    void* sd = nullptr;
    LocalPipeSecurityDescriptor() noexcept = default;
    ~LocalPipeSecurityDescriptor() noexcept;
    LocalPipeSecurityDescriptor(const LocalPipeSecurityDescriptor&) = delete;
    LocalPipeSecurityDescriptor& operator=(const LocalPipeSecurityDescriptor&) = delete;
    LocalPipeSecurityDescriptor(LocalPipeSecurityDescriptor&& other) noexcept;
    LocalPipeSecurityDescriptor& operator=(LocalPipeSecurityDescriptor&& other) noexcept;
    void reset() noexcept;
};

// Builds a protected current-user-only DACL using runtime-loaded advapi32.dll
// (zero static import). Fails closed (returns false, out.sd == nullptr) if
// advapi32.dll or any security API call fails.
[[nodiscard]] bool build_local_user_pipe_sd(LocalPipeSecurityDescriptor& out,
                                            std::string* out_error = nullptr,
                                            bool simulate_advapi_failure = false) noexcept;
#endif

// Opt-in local Windows Named Pipe server (`\\.\pipe\VISE-Menu-Control`).
// Never starts unless explicitly enabled via `start()`. Gracefully stops on disable/unload.
class MenuControlPipeServer {
public:
    MenuControlPipeServer() = default;
    ~MenuControlPipeServer() { stop(); }

    MenuControlPipeServer(const MenuControlPipeServer&) = delete;
    MenuControlPipeServer& operator=(const MenuControlPipeServer&) = delete;

    // Starts listening on `pipe_name` (defaults to `\\.\pipe\VISE-Menu-Control`).
    // Returns false and fails closed if DACL construction or CreateNamedPipeW fails.
    bool start(std::wstring pipe_name = std::wstring(kControlPipeNameW));

    // Signals stop, cancels pending dispatcher ops, joins worker thread, closes pipe handle.
    void stop() noexcept;

    [[nodiscard]] bool is_running() const noexcept {
        return running_.load(std::memory_order_acquire);
    }

    [[nodiscard]] std::string last_error() const {
        std::lock_guard<std::mutex> lk(error_mutex_);
        return last_error_;
    }

    [[nodiscard]] std::string pipe_name_utf8() const {
        std::lock_guard<std::mutex> lk(error_mutex_);
        return pipe_name_utf8_;
    }

    [[nodiscard]] ControlPipeDispatcher& dispatcher() noexcept { return dispatcher_; }

private:
#if defined(_WIN32) && !defined(PENGVIN_NATIVE)
    void worker_main();
    void serve_client();
    void drain_before_disconnect() noexcept;
    bool write_all_overlapped(const char* data, std::size_t len, unsigned long timeout_ms);
    void set_error(std::string err);
#endif

    ControlPipeDispatcher dispatcher_{};
    std::mutex lifecycle_mutex_;
    std::atomic<bool> running_{false};
    std::atomic<bool> stop_requested_{false};
    std::thread worker_;
    mutable std::mutex error_mutex_;
    std::string last_error_;
    std::string pipe_name_utf8_{kControlPipeNameUtf8};
#if defined(_WIN32) && !defined(PENGVIN_NATIVE)
    std::wstring pipe_name_w_{kControlPipeNameW};
    LocalPipeSecurityDescriptor sd_{};
    void* pipe_handle_ = nullptr; // HANDLE (INVALID_HANDLE_VALUE when closed)
    void* stop_event_ = nullptr;  // HANDLE
    void* io_event_ = nullptr;    // HANDLE
#endif
};

} // namespace vise_menu
