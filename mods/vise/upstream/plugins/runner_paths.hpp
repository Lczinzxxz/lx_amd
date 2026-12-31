#pragma once

#include <filesystem>
#include <fstream>
#include <string>

namespace vise::launcher {

// Parse a single-line game-dir.txt file used by native runners such as
// LarpSandwich_Native (written by MAKE.cmd beside bin\).
inline std::filesystem::path read_game_dir_txt(const std::filesystem::path& file) {
    std::error_code ec;
    if (!std::filesystem::is_regular_file(file, ec)) {
        return {};
    }
    std::ifstream in(file, std::ios::binary);
    if (!in) {
        return {};
    }
    std::string line;
    if (!std::getline(in, line)) {
        return {};
    }
    if (line.size() >= 3u && static_cast<unsigned char>(line[0]) == 0xEFu &&
        static_cast<unsigned char>(line[1]) == 0xBBu && static_cast<unsigned char>(line[2]) == 0xBFu) {
        line.erase(0, 3);
    }
    while (!line.empty() && (line.back() == '\r' || line.back() == '\n' || line.back() == ' ' || line.back() == '\t')) {
        line.pop_back();
    }
    std::size_t first = 0;
    while (first < line.size() && (line[first] == ' ' || line[first] == '\t')) {
        ++first;
    }
    line.erase(0, first);
    if (line.size() >= 2u && line.front() == '"' && line.back() == '"') {
        line = line.substr(1, line.size() - 2);
    }
    if (line.empty()) {
        return {};
    }
    try {
        return std::filesystem::path(std::u8string(reinterpret_cast<const char8_t*>(line.data()), line.size()));
    } catch (...) {
        return {};
    }
}

} // namespace vise::launcher

#ifdef _WIN32
#include "vodka_paths.hpp"

namespace vise::launcher {

template <typename Accept>
inline std::filesystem::path find_game_root(const std::filesystem::path& base_dir,
                                            const std::filesystem::path& exe,
                                            Accept accept, std::string& tried) {
    namespace fs = std::filesystem;
    const auto record = [&](const fs::path& path) {
        const auto bytes = path.u8string();
        tried += " ";
        tried.append(reinterpret_cast<const char*>(bytes.data()), bytes.size());
    };
    const auto probe = [&](const fs::path& dir) -> fs::path {
        if (!dir.is_absolute()) return {};
        for (const auto& candidate : {dir, dir / L"game", dir / L"GTA6", dir / L"content"}) {
            if (accept(candidate)) return candidate;
            record(candidate);
        }
        return {};
    };
    for (const auto* var : {L"VISE_GAME_DIR", L"LARP_GAME_DIR", L"VICTORY_GAME_EXE"}) {
        fs::path dir = env(var);
        if (_wcsicmp(var, L"VICTORY_GAME_EXE") == 0) dir = dir.parent_path();
        if (auto found = probe(dir); !found.empty()) return found;
    }
    const fs::path local = env(L"LOCALAPPDATA");
    const fs::path roaming = env(L"APPDATA");
    for (const auto& dir : {exe, exe.parent_path(), base_dir, base_dir.parent_path()}) {
        if (auto found = probe(dir); !found.empty()) return found;
    }
    for (const auto& dir : {base_dir, base_dir.parent_path(), exe, exe.parent_path(),
                            local / L"Darner", roaming / L"Darner", local / L"Hustler"}) {
        if (!dir.is_absolute()) continue;
        const auto file = dir / L"game-dir.txt";
        record(file);
        if (auto found = probe(read_game_dir_txt(file)); !found.empty()) return found;
    }
    // Unbranded hosts can also run VODKA or its fork Tequila. Check their
    // settings after runner paths, the running host's own launcher first.
    if (roaming.is_absolute()) {
        const bool tequila_host = host_is_tequila();
        for (const bool tequila : {tequila_host, !tequila_host}) {
            record(roaming / (tequila ? L"app.tequila.launcher/launcher-config.json"
                                      : L"app.skuza.vodka/launcher-config.json"));
            if (auto found = probe(tequila ? tequilaFolder() : vodkaFolder()); !found.empty()) return found;
        }
    }
    for (const auto& dir : {local / L"VODKA", local / L"app.skuza.vodka"}) {
        if (!dir.is_absolute()) continue;
        const auto file = dir / L"launcher-config.json";
        record(file);
        if (auto found = probe(read_vodka_config(file)); !found.empty()) return found;
    }
    std::error_code ec;
    return probe(fs::current_path(ec));
}

} // namespace vise::launcher
#endif
