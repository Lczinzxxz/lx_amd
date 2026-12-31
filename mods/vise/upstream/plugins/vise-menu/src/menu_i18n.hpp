#pragma once

#include <algorithm>
#include <cctype>
#include <cstddef>
#include <cstdint>
#include <filesystem>
#include <mutex>
#include <string>
#include <string_view>
#include <unordered_map>
#include <vector>

namespace vise_menu {

inline constexpr std::uintmax_t kMaxLocaleFileBytes = 4u * 1024u * 1024u;
inline constexpr std::size_t    kMaxLocaleEntries   = 32768u;
inline constexpr std::string_view kDefaultLanguageCode = "en";
inline constexpr std::string_view kZhCnLanguageCode    = "zh-CN";

struct LocaleDescriptor {
    std::string code;
    std::string display_name;
    bool builtin = false;
    bool has_override_file = false;
};

// Sanitizes a language code into a safe BCP-47-style token ([A-Za-z0-9_-], max 16 chars).
// Normalizes common aliases ("zh", "zh_cn", "zh-cn" -> "zh-CN"; "en_us", "en-us" -> "en").
[[nodiscard]] inline std::string sanitize_language_code(std::string_view raw) {
    std::string clean;
    clean.reserve(std::min<std::size_t>(raw.size(), 16u));
    for (char c : raw) {
        const auto uc = static_cast<unsigned char>(c);
        if (std::isalnum(uc) || c == '-' || c == '_') {
            clean.push_back(c == '_' ? '-' : c);
            if (clean.size() >= 16u) {
                break;
            }
        }
    }
    if (clean.empty()) {
        return std::string(kDefaultLanguageCode);
    }
    std::string lower = clean;
    for (char& c : lower) {
        c = static_cast<char>(std::tolower(static_cast<unsigned char>(c)));
    }
    if (lower == "en" || lower == "en-us" || lower == "en-gb") {
        return "en";
    }
    if (lower == "zh" || lower == "zh-cn" || lower == "zh-hans" || lower == "cn") {
        return "zh-CN";
    }
    if (lower == "zh-tw" || lower == "zh-hant") {
        return "zh-TW";
    }
    if (lower == "pt" || lower == "pt-br") {
        return "pt-BR";
    }
    if (lower == "es" || lower == "es-es" || lower == "es-mx") {
        return "es";
    }
    if (lower == "de" || lower == "de-de") {
        return "de";
    }
    if (lower == "fr" || lower == "fr-fr") {
        return "fr";
    }
    if (lower == "ru" || lower == "ru-ru") {
        return "ru";
    }
    return clean;
}

// UTF-8 utilities (strictly validates continuation bytes & rejects overlong/surrogate sequences).
[[nodiscard]] bool decode_utf8_codepoint(std::string_view text,
                                         std::size_t& pos,
                                         std::uint32_t& out_cp) noexcept;
[[nodiscard]] bool is_valid_utf8(std::string_view text) noexcept;
[[nodiscard]] bool string_contains_non_ascii(std::string_view text) noexcept;
[[nodiscard]] bool is_cjk_codepoint(std::uint32_t cp) noexcept;
[[nodiscard]] bool string_contains_cjk(std::string_view text) noexcept;
void append_utf8_codepoint(std::string& out, std::uint32_t cp);

// Upper case for headings: Latin letters with their accents. Other scripts stay as they are.
[[nodiscard]] std::string to_upper_latin(std::string_view text);

// Resolves default `<vise-menu.asi dir>/locales` directory.
[[nodiscard]] std::filesystem::path resolve_default_locales_dir();

// Parses a community locale JSON file (flat `{ "English Key": "Translated Value", ... }`
// with optional `"_name": "..."` or `"_meta": { "name": "..." }`).
// Decodes standard JSON escapes including `\uXXXX` and surrogate pairs into UTF-8.
[[nodiscard]] bool parse_locale_json(std::string_view raw,
                                     std::unordered_map<std::string, std::string>& out_strings,
                                     std::string& out_display_name);

// Thread-safe localization manager supporting built-in English (`en`), complete
// built-in Simplified Chinese (`zh-CN`), and drop-in community JSON overrides
// under `plugins/locales/<lang>.json` (e.g. fr.json, de.json, es.json, ru.json, pt-BR.json).
class MenuI18n {
public:
    MenuI18n();
    explicit MenuI18n(std::filesystem::path locales_dir);

    void set_locales_dir(std::filesystem::path locales_dir);
    [[nodiscard]] std::filesystem::path locales_dir() const;

    // Creates `locales_dir` if missing, then scans it for safe `.json` overrides.
    void refresh_locales();
    // Includes the initial scan, which can run before the host logger is attached.
    [[nodiscard]] std::vector<std::string> take_load_warnings();

    // Sets active language code (normalized via sanitize_language_code).
    // Returns true if the language is built-in or discovered in `locales_dir`;
    // unknown codes fall back cleanly to `"en"`.
    bool set_language(std::string_view code);
    [[nodiscard]] std::string language() const;
    [[nodiscard]] std::string language_display_name(std::string_view code) const;
    [[nodiscard]] std::vector<LocaleDescriptor> available_locales() const;

    // True when the active language or any loaded override contains non-ASCII / CJK glyphs.
    [[nodiscard]] bool active_language_needs_cjk() const;

    // Translates `key` into the active language:
    //   1. Exact JSON override for the active language
    //   2. Non-zh-CN: JSON override prefix followed by a runtime value
    //      zh-CN: exact built-in translation, then built-in dynamic/structured
    //      rules (so a broad JSON prefix override such as "Spawning " does not
    //      shadow structured translations like "Spawning NPC: Cop..."), then
    //      JSON override prefix, then built-in stem/prefix rules
    //   3. Original English `key`
    [[nodiscard]] std::string translate(std::string_view key) const;
    [[nodiscard]] std::string translate_in(std::string_view code, std::string_view key) const;

    // Looks `key` up in the active language without the embedded-ID expansion that
    // translate() applies to unresolved text. Returns false (and leaves `out`
    // untouched) when the key has no translation, so callers can tell a scoped
    // hit from a miss that merely got rewritten.
    [[nodiscard]] bool translate_scoped(std::string_view key, std::string& out) const;

    // Built-in translation only: ignores locale packs so safety-critical wording
    // (for example the save-while-disguised warning) cannot be replaced by an
    // installed override. Falls back to the English `key`.
    [[nodiscard]] std::string translate_builtin(std::string_view key) const;

    // Collects all UTF-8 strings belonging to the active language (plus all locale
    // display names) so font atlas builders guarantee complete glyph coverage.
    [[nodiscard]] std::string collect_active_utf8_corpus() const;

    // Monotonic revision incremented on language change or locale reload.
    [[nodiscard]] std::uint64_t revision() const noexcept;

private:
    struct LoadedOverride {
        std::string code;
        std::string display_name;
        std::unordered_map<std::string, std::string> strings;
    };

    void refresh_locales_locked();
    [[nodiscard]] std::string translate_locked(const std::string& code, std::string_view key) const;

    mutable std::mutex mutex_;
    std::filesystem::path locales_dir_;
    std::string active_language_{"en"};
    std::unordered_map<std::string, LoadedOverride> overrides_;
    std::vector<std::string> load_warnings_;
    std::uint64_t revision_ = 1u;
};

// Global localization instance shared by MenuUi, Trainer, and D3D11/DX12 overlays.
[[nodiscard]] MenuI18n& global_menu_i18n();

// Convenience wrapper delegating to global_menu_i18n().translate(key).
[[nodiscard]] inline std::string tr(std::string_view key) {
    return global_menu_i18n().translate(key);
}

} // namespace vise_menu
