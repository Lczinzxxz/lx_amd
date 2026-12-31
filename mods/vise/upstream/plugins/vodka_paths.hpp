#pragma once

#include <string>
#include <string_view>
#ifdef _WIN32
#include <windows.h>
#include <cstdio>
#endif

namespace vise::launcher {

namespace detail {
inline std::string extract_json_path_key(const std::string& s, const char* key, size_t key_len) {
    size_t search_from = 0;
    while (search_from < s.size()) {
        auto pos = s.find(key, search_from);
        if (pos == s.npos) return {};
        auto colon = s.find(':', pos + key_len);
        if (colon == s.npos) return {};
        auto val = s.find_first_not_of(" \t\r\n", colon + 1);
        if (val == s.npos) return {};
        if (s[val] != '"') {
            search_from = val + 1;
            continue;
        }
        std::string path;
        size_t i = val + 1;
        bool valid = true;
        for (; i < s.size() && s[i] != '"'; ++i) {
            if (s[i] == '\\' && (++i == s.size() || (s[i] != '\\' && s[i] != '/'))) {
                valid = false;
                break;
            }
            if (static_cast<unsigned char>(s[i]) < 0x20) {
                valid = false;
                break;
            }
            path += s[i];
        }
        if (valid && i < s.size() && !path.empty()) return path;
        search_from = (i < s.size()) ? i + 1 : s.size();
    }
    return {};
}
} // namespace detail

// Extract the UTF-8 path, accepting both camelCase ("gameDir") and snake_case
// ("game_dir") keys and escaped separators used by VODKA launcher configs.
inline std::string game_dir_utf8(const std::string& s) {
    for (const char* key : {"\"gameDir\"", "\"game_dir\"", "\"gamePath\"", "\"game_path\"",
                            "\"installDir\"", "\"titleDir\""}) {
        auto path = detail::extract_json_path_key(s, key, std::char_traits<char>::length(key));
        if (!path.empty()) return path;
    }
    return {};
}

#ifdef _WIN32
inline std::wstring env(const wchar_t* name) {
    const DWORD n = GetEnvironmentVariableW(name, nullptr, 0);
    if (!n || n > 32768) return {};
    std::wstring s(n, 0);
    const DWORD len = GetEnvironmentVariableW(name, s.data(), n);
    if (len >= n) return {};
    s.resize(len);
    return s;
}

// Vodka keeps the game in a separate directory. Read just the gameDir
// string from its local launcher settings. Never modify launcher settings.
inline std::wstring read_vodka_config(const std::wstring& file) {
    FILE* f = nullptr;
    _wfopen_s(&f, file.c_str(), L"rb");
    if (!f) return {};
    std::string s(65536, 0);
    const size_t read = fread(s.data(), 1, s.size(), f);
    s.resize(read);
    fclose(f);
    const auto path = game_dir_utf8(s);
    if (path.empty()) return {};
    int n = MultiByteToWideChar(CP_UTF8, MB_ERR_INVALID_CHARS, path.data(), int(path.size()), nullptr, 0);
    if (!n) return {};
    std::wstring dir(n, 0);
    MultiByteToWideChar(CP_UTF8, MB_ERR_INVALID_CHARS, path.data(), int(path.size()), dir.data(), n);
    return dir;
}

inline std::wstring vodkaFolder() {
    const auto app = env(L"APPDATA");
    if (app.empty()) return {};
    return read_vodka_config(app + L"\\app.skuza.vodka\\launcher-config.json");
}

// Tequila is a VODKA fork. Its launcher writes the same launcher-config.json
// layout under its own settings folder.
inline std::wstring tequilaFolder() {
    const auto app = env(L"APPDATA");
    if (app.empty()) return {};
    return read_vodka_config(app + L"\\app.tequila.launcher\\launcher-config.json");
}

// `tequila.exe` and `Tequila-2.exe`. With both launchers installed, the
// running host decides whose settings are read first.
inline bool host_is_tequila() {
    wchar_t buf[4096]{};
    const DWORD n = GetModuleFileNameW(nullptr, buf, 4096);
    if (!n || n >= 4096) return false;
    std::wstring_view name(buf, n);
    const auto slash = name.find_last_of(L"/\\");
    if (slash != name.npos) name.remove_prefix(slash + 1);
    constexpr std::wstring_view prefix{L"tequila"};
    return name.size() >= prefix.size() && _wcsnicmp(name.data(), prefix.data(), prefix.size()) == 0;
}
#endif
} // namespace vise::launcher
