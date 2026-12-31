#pragma once
#if defined(_WIN32) && !defined(PENGVIN_NATIVE)
#include <windows.h>
#include <string>
#include "../../runner_paths.hpp"
namespace vise_menu::art {
using vise::launcher::env;

inline std::wstring under(std::wstring dir) {
    for (int i = 0; i < 5 && !dir.empty(); ++i) {
        auto p = dir + L"\\data\\ttdb\\ui\\ttdb_ui.ttpf";
        DWORD attr = GetFileAttributesW(p.c_str());
        if (attr != INVALID_FILE_ATTRIBUTES && !(attr & FILE_ATTRIBUTE_DIRECTORY)) return p;
        auto at = dir.find_last_of(L"/\\");
        if (at == std::wstring::npos) break;
        dir.resize(at);
    }
    return {};
}

inline std::wstring storePath(const std::wstring& mods) {
    const auto override_dir = env(L"VISE_GAME_DIR");
    if (!override_dir.empty()) return under(override_dir);
    if (auto p = under(mods); !p.empty()) return p;
    namespace fs = std::filesystem;
    wchar_t buf[4096]{};
    const DWORD n = GetModuleFileNameW(nullptr, buf, 4096);
    const auto exe = n && n < 4096 ? fs::path(buf).parent_path() : fs::path{};
    std::string tried;
    const auto root = vise::launcher::find_game_root(mods, exe, [](const fs::path& dir) {
        std::error_code ec;
        return fs::is_regular_file(dir / L"data/ttdb/ui/ttdb_ui.ttpf", ec);
    }, tried);
    if (!root.empty()) return (root / L"data/ttdb/ui/ttdb_ui.ttpf").wstring();
    std::error_code ec;
    if (auto p = under(exe.wstring()); !p.empty()) return p;
    return under(fs::current_path(ec).wstring());
}

} // namespace vise_menu::art
#else
// PengVIn (Linux). This process's executable is PengVIn rather than the game, so the exe-folder
// step uses the folder holding the title's executable that PengVIn reports (ABI 1.6
// title_dir; empty on older hosts, where the step finds nothing). The Vodka launcher lookup has
// no Linux counterpart. Paths are UTF-8 on Linux; the wide string keeps ttpf::open's signature.
#include "vise_menu_platform.hpp"

#include <cstdlib>
#include <filesystem>
#include <string>
#include <system_error>
namespace vise_menu::art {

inline std::filesystem::path under(std::filesystem::path dir) {
    for (int i = 0; i < 5 && !dir.empty(); ++i) {
        const auto p = dir / "data" / "ttdb" / "ui" / "ttdb_ui.ttpf";
        std::error_code ec;
        if (std::filesystem::is_regular_file(p, ec)) return p;
        if (!dir.has_parent_path() || dir.parent_path() == dir) break;
        dir = dir.parent_path();
    }
    return {};
}

inline std::wstring storePath(const std::wstring& mods) {
    if (const char* overrideDir = std::getenv("VISE_GAME_DIR"); overrideDir && *overrideDir) {
        return under(std::filesystem::path(overrideDir)).wstring();
    }
    if (!mods.empty()) {
        if (auto p = under(std::filesystem::path(mods)); !p.empty()) return p.wstring();
    }
    if (const auto exe_dir = vise_menu::platform::title_dir(); !exe_dir.empty()) {
        if (auto p = under(exe_dir); !p.empty()) return p.wstring();
    }
    std::error_code ec;
    const auto cwd = std::filesystem::current_path(ec);
    return ec ? std::wstring{} : under(cwd).wstring();
}

} // namespace vise_menu::art
#endif
