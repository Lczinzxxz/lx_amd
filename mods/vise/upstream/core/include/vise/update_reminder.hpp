#pragma once

// Portable release check for the bottom-right "Outdated VISE" watermark.
// The core DLL owns the live atomics. vise-menu flips them through
// VISE::_SET_UPDATE_REMINDER (no vise.h change, no new DLL export) and
// persists the same flag as [vise] update_reminder in vise.ini.

#include <algorithm>
#include <atomic>
#include <charconv>
#include <cstddef>
#include <cstdint>
#include <mutex>
#include <string>
#include <string_view>
#include <utility>
#include <vector>

#ifndef VISE_RELEASE_VERSION
#define VISE_RELEASE_VERSION "1.2.0"
#endif

namespace vise::core {

inline constexpr std::string_view kEmbeddedReleaseVersion{VISE_RELEASE_VERSION};
inline constexpr std::string_view kOutdatedWatermarkTitle{"Outdated VISE"};
inline constexpr std::string_view kUpdateLinePrefix{"Update to: "};

// "VISEUPDS" packed high-byte first, same scheme as the other VISE::_ natives.
inline constexpr uint64_t update_reminder_set_native_hash = 0x5649534555504453ull;
inline constexpr const char* update_reminder_set_native_name = "VISE::_SET_UPDATE_REMINDER";

struct ReleaseVersion {
    uint32_t major = 0;
    uint32_t minor = 0;
    uint32_t patch = 0;
    bool prerelease = false;
    std::vector<std::string> pre_ids;
    std::string display;
};

struct UpdateWatermark {
    bool visible = false;
    std::string title;
    std::string update_line;
};

[[nodiscard]] inline bool is_ascii_digit(char c) noexcept
{
    return c >= '0' && c <= '9';
}

[[nodiscard]] inline bool is_pre_ident_char(char c) noexcept
{
    return is_ascii_digit(c) || (c >= 'A' && c <= 'Z') || (c >= 'a' && c <= 'z') || c == '-';
}

[[nodiscard]] inline bool is_build_char(char c) noexcept
{
    return is_pre_ident_char(c) || c == '.';
}

[[nodiscard]] inline std::string_view trim_ascii_ws(std::string_view text) noexcept
{
    while (!text.empty() &&
           (text.front() == ' ' || text.front() == '\t' || text.front() == '\r' ||
            text.front() == '\n'))
        text.remove_prefix(1u);
    while (!text.empty() &&
           (text.back() == ' ' || text.back() == '\t' || text.back() == '\r' ||
            text.back() == '\n'))
        text.remove_suffix(1u);
    return text;
}

[[nodiscard]] inline bool parse_u32_prefix(std::string_view text, uint32_t& value,
                                           std::size_t& consumed)
{
    if (text.empty() || !is_ascii_digit(text.front()))
        return false;
    const char* const begin = text.data();
    const char* const end = begin + text.size();
    const auto parsed = std::from_chars(begin, end, value);
    if (parsed.ec != std::errc{} || parsed.ptr == begin)
        return false;
    consumed = static_cast<std::size_t>(parsed.ptr - begin);
    return true;
}

// Accepts an optional leading v/V, MAJOR.MINOR.PATCH, an optional -prerelease
// and an optional +build (build is ignored). Empty or partial versions fail.
[[nodiscard]] inline bool parse_release_version(std::string_view text, ReleaseVersion& out)
{
    text = trim_ascii_ws(text);
    if (text.empty() || text.size() > 128u)
        return false;
    if (text.front() == 'v' || text.front() == 'V')
        text.remove_prefix(1u);
    if (text.empty())
        return false;

    ReleaseVersion parsed{};
    std::size_t consumed = 0u;
    if (!parse_u32_prefix(text, parsed.major, consumed))
        return false;
    text.remove_prefix(consumed);
    if (text.empty() || text.front() != '.')
        return false;
    text.remove_prefix(1u);
    if (!parse_u32_prefix(text, parsed.minor, consumed))
        return false;
    text.remove_prefix(consumed);
    if (text.empty() || text.front() != '.')
        return false;
    text.remove_prefix(1u);
    if (!parse_u32_prefix(text, parsed.patch, consumed))
        return false;
    text.remove_prefix(consumed);

    std::string pre_text;
    if (!text.empty() && text.front() == '-') {
        text.remove_prefix(1u);
        const std::size_t pre_end = text.find('+');
        const std::string_view pre = text.substr(0u, pre_end);
        if (pre.empty())
            return false;
        std::size_t ident_begin = 0u;
        for (std::size_t i = 0u; i <= pre.size(); ++i) {
            const bool boundary = (i == pre.size()) || pre[i] == '.';
            if (!boundary) {
                if (!is_pre_ident_char(pre[i]))
                    return false;
                continue;
            }
            if (i == ident_begin)
                return false;
            parsed.pre_ids.emplace_back(pre.substr(ident_begin, i - ident_begin));
            ident_begin = i + 1u;
        }
        parsed.prerelease = true;
        pre_text.assign(pre.data(), pre.size());
        text.remove_prefix(pre.size());
    }

    if (!text.empty()) {
        if (text.front() != '+')
            return false;
        text.remove_prefix(1u);
        if (text.empty())
            return false;
        for (const char c : text) {
            if (!is_build_char(c))
                return false;
        }
    }

    parsed.display = std::to_string(parsed.major) + "." + std::to_string(parsed.minor) + "." +
                     std::to_string(parsed.patch);
    if (parsed.prerelease) {
        parsed.display.push_back('-');
        parsed.display += pre_text;
    }
    out = std::move(parsed);
    return true;
}

[[nodiscard]] inline int compare_pre_ident(std::string_view a, std::string_view b)
{
    const bool a_num = !a.empty() &&
                       std::all_of(a.begin(), a.end(), [](char c) { return is_ascii_digit(c); });
    const bool b_num = !b.empty() &&
                       std::all_of(b.begin(), b.end(), [](char c) { return is_ascii_digit(c); });
    if (a_num && b_num) {
        uint64_t av = 0u;
        uint64_t bv = 0u;
        const auto ar = std::from_chars(a.data(), a.data() + a.size(), av);
        const auto br = std::from_chars(b.data(), b.data() + b.size(), bv);
        if (ar.ec != std::errc{} || br.ec != std::errc{})
            return a < b ? -1 : (a > b ? 1 : 0);
        if (av < bv)
            return -1;
        if (av > bv)
            return 1;
        return 0;
    }
    if (a_num && !b_num)
        return -1;
    if (!a_num && b_num)
        return 1;
    if (a < b)
        return -1;
    if (a > b)
        return 1;
    return 0;
}

// SemVer precedence. A release is newer than the prerelease of the same triple.
[[nodiscard]] inline int compare_release_versions(const ReleaseVersion& a, const ReleaseVersion& b)
{
    if (a.major != b.major)
        return a.major < b.major ? -1 : 1;
    if (a.minor != b.minor)
        return a.minor < b.minor ? -1 : 1;
    if (a.patch != b.patch)
        return a.patch < b.patch ? -1 : 1;
    if (!a.prerelease && !b.prerelease)
        return 0;
    if (!a.prerelease && b.prerelease)
        return 1;
    if (a.prerelease && !b.prerelease)
        return -1;
    const std::size_t count =
        a.pre_ids.size() < b.pre_ids.size() ? a.pre_ids.size() : b.pre_ids.size();
    for (std::size_t i = 0u; i < count; ++i) {
        const int cmp = compare_pre_ident(a.pre_ids[i], b.pre_ids[i]);
        if (cmp != 0)
            return cmp;
    }
    if (a.pre_ids.size() < b.pre_ids.size())
        return -1;
    if (a.pre_ids.size() > b.pre_ids.size())
        return 1;
    return 0;
}

// True only when both sides parse and `latest` is strictly newer than `current`.
[[nodiscard]] inline bool is_newer_release(std::string_view current, std::string_view latest)
{
    ReleaseVersion cur{};
    ReleaseVersion lat{};
    if (!parse_release_version(current, cur) || !parse_release_version(latest, lat))
        return false;
    return compare_release_versions(lat, cur) > 0;
}

[[nodiscard]] inline std::string format_update_line(std::string_view display_version)
{
    std::string line;
    line.reserve(kUpdateLinePrefix.size() + display_version.size());
    line.append(kUpdateLinePrefix);
    line.append(display_version);
    return line;
}

[[nodiscard]] inline UpdateWatermark evaluate_update_watermark(bool reminder_enabled,
                                                               std::string_view current,
                                                               std::string_view latest)
{
    UpdateWatermark out{};
    if (!reminder_enabled)
        return out;
    ReleaseVersion cur{};
    ReleaseVersion lat{};
    if (!parse_release_version(current, cur) || !parse_release_version(latest, lat))
        return out;
    if (compare_release_versions(lat, cur) <= 0)
        return out;
    out.visible = true;
    out.title.assign(kOutdatedWatermarkTitle);
    out.update_line = format_update_line(lat.display);
    return out;
}

// First JSON string value of "tag_name". Objects and arrays around it are ignored.
[[nodiscard]] inline bool extract_release_tag_name(std::string_view json, std::string& out_tag)
{
    constexpr std::string_view kKey{"\"tag_name\""};
    std::size_t pos = 0u;
    while (pos < json.size()) {
        const std::size_t found = json.find(kKey, pos);
        if (found == std::string_view::npos)
            return false;
        const std::size_t after_key = found + kKey.size();
        if (after_key < json.size()) {
            const char next = json[after_key];
            if (is_pre_ident_char(next)) {
                pos = after_key;
                continue;
            }
        }
        std::size_t i = after_key;
        while (i < json.size() &&
               (json[i] == ' ' || json[i] == '\t' || json[i] == '\n' || json[i] == '\r'))
            ++i;
        if (i >= json.size() || json[i] != ':') {
            pos = after_key;
            continue;
        }
        ++i;
        while (i < json.size() &&
               (json[i] == ' ' || json[i] == '\t' || json[i] == '\n' || json[i] == '\r'))
            ++i;
        if (i >= json.size() || json[i] != '"') {
            pos = after_key;
            continue;
        }
        ++i;
        std::string value;
        bool closed = false;
        while (i < json.size()) {
            const char c = json[i++];
            if (c == '\\') {
                if (i >= json.size())
                    return false;
                const char escaped = json[i++];
                if (escaped == '"' || escaped == '\\' || escaped == '/')
                    value.push_back(escaped);
                else if (escaped == 'n')
                    value.push_back('\n');
                else if (escaped == 't')
                    value.push_back('\t');
                else if (escaped == 'r')
                    value.push_back('\r');
                else if (escaped == 'u') {
                    if (i + 4u > json.size())
                        return false;
                    i += 4u;
                } else {
                    return false;
                }
            } else if (c == '"') {
                closed = true;
                break;
            } else if (static_cast<unsigned char>(c) < 0x20u) {
                return false;
            } else {
                value.push_back(c);
            }
        }
        if (!closed || value.empty())
            return false;
        out_tag = std::move(value);
        return true;
    }
    return false;
}

// Live watermark gate. `latest_version` is the display form (no leading v, no +build).
class UpdateReminderState {
public:
    void set_enabled(bool enabled) noexcept
    {
        enabled_.store(enabled, std::memory_order_release);
    }

    [[nodiscard]] bool enabled() const noexcept
    {
        return enabled_.load(std::memory_order_acquire);
    }

    [[nodiscard]] bool checked() const noexcept
    {
        return checked_.load(std::memory_order_acquire);
    }

    [[nodiscard]] bool outdated() const noexcept
    {
        return outdated_.load(std::memory_order_acquire);
    }

    [[nodiscard]] std::string latest_version() const
    {
        std::lock_guard<std::mutex> lock(version_mu_);
        return latest_version_;
    }

    [[nodiscard]] bool watermark_visible() const noexcept
    {
        return enabled() && checked() && outdated();
    }

    [[nodiscard]] std::string watermark_title() const
    {
        if (!watermark_visible())
            return {};
        return std::string(kOutdatedWatermarkTitle);
    }

    [[nodiscard]] std::string watermark_update_line() const
    {
        if (!watermark_visible())
            return {};
        std::lock_guard<std::mutex> lock(version_mu_);
        if (latest_version_.empty())
            return {};
        return format_update_line(latest_version_);
    }

    // One finished lookup. An unparseable tag records a completed check that
    // stays hidden. Disabling the reminder hides the watermark immediately
    // and keeps the recorded result for a later re-enable.
    void apply_fetched_release(std::string_view current, std::string_view tag_or_empty)
    {
        ReleaseVersion lat{};
        std::string display;
        bool newer = false;
        if (parse_release_version(tag_or_empty, lat)) {
            display = lat.display;
            newer = is_newer_release(current, tag_or_empty);
        }
        {
            std::lock_guard<std::mutex> lock(version_mu_);
            latest_version_ = std::move(display);
        }
        outdated_.store(newer, std::memory_order_release);
        checked_.store(true, std::memory_order_release);
    }

    void note_check_failed()
    {
        {
            std::lock_guard<std::mutex> lock(version_mu_);
            latest_version_.clear();
        }
        outdated_.store(false, std::memory_order_release);
        checked_.store(true, std::memory_order_release);
    }

    void reset()
    {
        enabled_.store(true, std::memory_order_release);
        checked_.store(false, std::memory_order_release);
        outdated_.store(false, std::memory_order_release);
        std::lock_guard<std::mutex> lock(version_mu_);
        latest_version_.clear();
    }

private:
    std::atomic<bool> enabled_{true};
    std::atomic<bool> checked_{false};
    std::atomic<bool> outdated_{false};
    mutable std::mutex version_mu_{};
    std::string latest_version_{};
};

[[nodiscard]] inline UpdateReminderState& update_reminder_state()
{
    static UpdateReminderState state;
    return state;
}

[[nodiscard]] inline std::string_view ini_line_ending(std::string_view text) noexcept
{
    return text.find("\r\n") != std::string_view::npos ? std::string_view{"\r\n"}
                                                       : std::string_view{"\n"};
}

[[nodiscard]] inline std::string_view strip_ini_comment(std::string_view line) noexcept
{
    bool in_quote = false;
    for (std::size_t i = 0u; i < line.size(); ++i) {
        const char c = line[i];
        if (c == '"')
            in_quote = !in_quote;
        else if (!in_quote && (c == '#' || c == ';'))
            return trim_ascii_ws(line.substr(0u, i));
    }
    return trim_ascii_ws(line);
}

[[nodiscard]] inline std::string ascii_lower_copy(std::string_view text)
{
    std::string out(text);
    for (char& c : out) {
        if (c >= 'A' && c <= 'Z')
            c = static_cast<char>(c - 'A' + 'a');
    }
    return out;
}

[[nodiscard]] inline bool ini_section_name(std::string_view line, std::string& name)
{
    if (line.size() < 3u || line.front() != '[' || line.back() != ']')
        return false;
    name = ascii_lower_copy(trim_ascii_ws(line.substr(1u, line.size() - 2u)));
    return !name.empty();
}

[[nodiscard]] inline bool ini_assignment_key(std::string_view line, std::string& key)
{
    const std::size_t eq = line.find('=');
    if (eq == std::string_view::npos)
        return false;
    key = ascii_lower_copy(trim_ascii_ws(line.substr(0u, eq)));
    return !key.empty();
}

[[nodiscard]] inline bool ini_bool_value(std::string_view value, bool& out)
{
    const std::string lower = ascii_lower_copy(trim_ascii_ws(value));
    if (lower == "true" || lower == "1") {
        out = true;
        return true;
    }
    if (lower == "false" || lower == "0") {
        out = false;
        return true;
    }
    return false;
}

// Missing key defaults to on, matching CoreConfig::update_reminder.
// [luau] and [dev_bridge] copies of the key are ignored. Last [vise] value wins.
[[nodiscard]] inline bool read_update_reminder_enabled(std::string_view ini_text)
{
    if (ini_text.size() >= 3u &&
        static_cast<unsigned char>(ini_text[0]) == 0xEFu &&
        static_cast<unsigned char>(ini_text[1]) == 0xBBu &&
        static_cast<unsigned char>(ini_text[2]) == 0xBFu)
        ini_text.remove_prefix(3u);

    bool enabled = true;
    bool in_vise = true;
    std::size_t offset = 0u;
    while (offset <= ini_text.size()) {
        const std::size_t newline = ini_text.find('\n', offset);
        std::string_view raw = newline == std::string_view::npos
                                   ? ini_text.substr(offset)
                                   : ini_text.substr(offset, newline - offset);
        offset = newline == std::string_view::npos ? ini_text.size() + 1u : newline + 1u;
        if (!raw.empty() && raw.back() == '\r')
            raw.remove_suffix(1u);
        const std::string_view line = strip_ini_comment(raw);
        if (line.empty())
            continue;
        std::string section;
        if (ini_section_name(line, section)) {
            in_vise = (section == "vise");
            continue;
        }
        if (!in_vise)
            continue;
        std::string key;
        if (!ini_assignment_key(line, key))
            continue;
        if (key != "update_reminder" && key != "check_updates")
            continue;
        const std::size_t eq = line.find('=');
        bool value = true;
        if (ini_bool_value(line.substr(eq + 1u), value))
            enabled = value;
    }
    return enabled;
}

// Writes `update_reminder` / `check_updates` inside every [vise] region
// (keys before the first section count as [vise]). Inserts update_reminder
// when neither key is present. Other lines, including [luau], stay put.
[[nodiscard]] inline std::string rewrite_update_reminder_ini(std::string_view ini_text, bool enabled)
{
    std::string bom;
    if (ini_text.size() >= 3u &&
        static_cast<unsigned char>(ini_text[0]) == 0xEFu &&
        static_cast<unsigned char>(ini_text[1]) == 0xBBu &&
        static_cast<unsigned char>(ini_text[2]) == 0xBFu) {
        bom.assign(ini_text.data(), 3u);
        ini_text.remove_prefix(3u);
    }

    struct Line {
        std::string text;
        bool is_reminder_key = false;
        std::string key;
    };

    std::vector<Line> lines;
    bool in_vise = true;
    bool seen_section = false;
    std::size_t offset = 0u;
    while (offset <= ini_text.size()) {
        const std::size_t newline = ini_text.find('\n', offset);
        const bool last = newline == std::string_view::npos;
        std::string_view raw = last ? ini_text.substr(offset)
                                    : ini_text.substr(offset, newline - offset);
        offset = last ? ini_text.size() + 1u : newline + 1u;
        if (!raw.empty() && raw.back() == '\r')
            raw.remove_suffix(1u);
        if (last && raw.empty())
            break;

        Line line;
        line.text.assign(raw.data(), raw.size());
        const std::string_view stripped = strip_ini_comment(raw);
        std::string section;
        if (ini_section_name(stripped, section)) {
            seen_section = true;
            in_vise = (section == "vise");
        } else if (!stripped.empty()) {
            std::string key;
            if (in_vise && ini_assignment_key(stripped, key) &&
                (key == "update_reminder" || key == "check_updates")) {
                line.is_reminder_key = true;
                line.key = std::move(key);
            }
        }
        lines.push_back(std::move(line));
        if (last)
            break;
    }

    const std::string value = enabled ? "true" : "false";
    bool replaced = false;
    for (Line& line : lines) {
        if (!line.is_reminder_key)
            continue;
        line.text = line.key + " = " + value;
        replaced = true;
    }

    const std::string inserted = "update_reminder = " + value;
    if (!replaced) {
        std::size_t insert_at = 0u;
        if (!seen_section) {
            insert_at = lines.size();
        } else {
            for (std::size_t i = 0u; i < lines.size(); ++i) {
                std::string section;
                if (ini_section_name(strip_ini_comment(lines[i].text), section) && section == "vise") {
                    insert_at = i + 1u;
                    break;
                }
            }
        }
        Line extra;
        extra.text = inserted;
        lines.insert(lines.begin() + static_cast<std::ptrdiff_t>(insert_at), std::move(extra));
    }

    const std::string_view ending = ini_line_ending(ini_text);
    std::string out = std::move(bom);
    for (std::size_t i = 0u; i < lines.size(); ++i) {
        out += lines[i].text;
        if (i + 1u < lines.size() || !lines[i].text.empty())
            out.append(ending);
    }
    if (out.empty() || (out.size() >= ending.size() &&
                        std::string_view{out}.substr(out.size() - ending.size()) != ending))
        out.append(ending);
    return out;
}

} // namespace vise::core
