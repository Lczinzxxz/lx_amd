#pragma once
// The LX engine's own options (the F10 menu), changed from this menu through the engine's settings.ini.
// The engine gives the file's path in LARP_SETTINGS_FILE and follows what is written there.
#include <windows.h>

#include <cstdio>
#include <functional>
#include <string>
#include <vector>

namespace lxengine {

inline std::wstring path() {
    wchar_t buf[1024];
    const DWORD n = GetEnvironmentVariableW(L"LARP_SETTINGS_FILE", buf, 1024);
    return n && n < 1024 ? std::wstring(buf, n) : std::wstring();
}

// The file as UTF-8 text (a UTF-16 one, as PowerShell 5 writes it, is converted).
inline bool read(std::string& out) {
    FILE* f = nullptr;
    const std::wstring p = path();
    if (p.empty() || _wfopen_s(&f, p.c_str(), L"rb") || !f) return false;
    std::string raw;
    char buf[4096];
    for (size_t n; (n = std::fread(buf, 1, sizeof(buf), f)) > 0;) raw.append(buf, n);
    std::fclose(f);
    if (raw.size() >= 2 && raw[0] == '\xFF' && raw[1] == '\xFE') {
        const wchar_t* w = reinterpret_cast<const wchar_t*>(raw.data() + 2);
        const int len = int((raw.size() - 2) / 2);
        std::string u(size_t(WideCharToMultiByte(CP_UTF8, 0, w, len, nullptr, 0, nullptr, nullptr)), '\0');
        WideCharToMultiByte(CP_UTF8, 0, w, len, &u[0], int(u.size()), nullptr, nullptr);
        raw = u;
    }
    if (raw.compare(0, 3, "\xEF\xBB\xBF") == 0) raw.erase(0, 3);
    out = raw;
    return true;
}

inline std::string trimmed(const std::string& s) {
    const size_t a = s.find_first_not_of(" \t\r");
    if (a == std::string::npos) return "";
    return s.substr(a, s.find_last_not_of(" \t\r") - a + 1);
}

// Where the last `key = value` line of `key` starts and ends (without its line end).
inline bool find(const std::string& text, const std::string& key, size_t& from, size_t& to, std::string& value) {
    bool found = false;
    for (size_t at = 0; at < text.size();) {
        size_t end = text.find('\n', at);
        if (end == std::string::npos) end = text.size();
        const size_t stop = end > at && text[end - 1] == '\r' ? end - 1 : end;
        const std::string line = text.substr(at, stop - at);
        const size_t eq = line.find('=');
        if (eq != std::string::npos && trimmed(line.substr(0, eq)) == key) {
            std::string v = line.substr(eq + 1);
            const size_t c = v.find(" ;");
            if (c != std::string::npos) v.erase(c);
            from = at, to = stop, value = trimmed(v), found = true;
        }
        at = end + 1;
    }
    return found;
}

// Puts `key = value` in the file, through a new file moved over it: the engine never reads half a write.
inline bool write(const std::string& key, const std::string& value) {
    std::string text;
    if (!read(text)) return false;
    const std::string line = key + " = " + value;
    size_t from = 0, to = 0;
    std::string was;
    if (find(text, key, from, to, was)) {
        text.replace(from, to - from, line);
    } else {
        if (!text.empty() && text.back() != '\n') text += "\r\n";
        text += line + "\r\n";
    }
    const std::wstring p = path(), tmp = p + L".lxmenu";
    FILE* f = nullptr;
    if (_wfopen_s(&f, tmp.c_str(), L"wb") || !f) return false;
    const bool ok = std::fwrite(text.data(), 1, text.size(), f) == text.size();
    std::fclose(f);
    return ok && MoveFileExW(tmp.c_str(), p.c_str(), MOVEFILE_REPLACE_EXISTING) != 0;
}

struct Option {
    const char* key;
    const char* label;
    std::vector<std::string> values;  // as written in the file; 0 is "default"
    int chosen = 0;
};

inline std::vector<std::string> fovValues() { return {"default", "80", "85", "90", "95", "100", "105", "110", "115", "120"}; }
inline std::vector<std::string> densityValues() {
    return {"default", "0%", "10%", "25%", "40%", "50%", "65%", "75%", "85%", "100%", "125%", "150%"};
}
inline std::vector<std::string> distanceValues() {
    return {"default", "20%", "30%", "40%", "50%", "60%", "70%", "80%", "90%", "100%", "125%", "150%"};
}

inline std::vector<Option>& options() {
    static std::vector<Option> all = {
        {"fov_third_on_foot", "3ª pessoa, a pé", fovValues()},
        {"fov_third_vehicle", "3ª pessoa, no veículo", fovValues()},
        {"fov_first_on_foot", "1ª pessoa, a pé", fovValues()},
        {"fov_first_vehicle", "1ª pessoa, no veículo", fovValues()},
        {"draw_distance", "Distância de desenho", distanceValues()},
        {"crowd_density", "Densidade de pedestres", densityValues()},
        {"traffic_density", "Densidade do trânsito", densityValues()},
    };
    return all;
}

// What the file holds now (the F10 menu writes it too).
inline void refresh() {
    std::string text;
    if (!read(text)) return;
    for (Option& o : options()) {
        size_t from = 0, to = 0;
        std::string value;
        o.chosen = 0;
        if (!find(text, o.key, from, to, value)) continue;
        for (size_t i = 0; i < o.values.size(); i++)
            if (_stricmp(o.values[i].c_str(), value.c_str()) == 0) o.chosen = int(i);
    }
}

}  // namespace lxengine
