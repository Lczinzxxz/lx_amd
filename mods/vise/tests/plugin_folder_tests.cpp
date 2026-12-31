#include "plugin_folder.hpp"

#include <cstring>
#include <fstream>

namespace {
using namespace vise::port;
namespace fs = std::filesystem;

struct TempDir {
    fs::path path;
    explicit TempDir(const char* name) : path(fs::temp_directory_path() / (std::string("vise-plugin-folder-") + name))
    {
        fs::remove_all(path);
        fs::create_directories(path);
    }
    ~TempDir()
    {
        std::error_code ec;
        fs::remove_all(path, ec);
    }
    void file(const char* name) const { std::ofstream(path / name) << "x"; }
};

const char* check_only_plugins_by_name()
{
    TempDir d("names");
    for (const char* name : {"b.asi", "A.ASI", "b.ini", "readme.txt", "c.dll", "asi"})
        d.file(name);
    fs::create_directories(d.path / "folder.asi");
    fs::create_directories(d.path / "inner");
    d.file("inner/d.asi");
    const auto files = plugin_files(d.path);
    if (files.size() != 2)
        return "not just the two plugins";
    return files[0].filename() == "A.ASI" && files[1].filename() == "b.asi" ? nullptr : "wrong files or order";
}

const char* check_missing_folder_is_empty()
{
    TempDir d("missing");
    return plugin_files(d.path / "none").empty() ? nullptr : "files from a folder that is not there";
}

const char* check_own_folder_is_last()
{
    std::vector<PluginFolder> f{{"mine", "m", true}, {"z", "z"}, {"a", "a"}};
    mods_first(f);
    return f[0].name == "z" && f[1].name == "a" && f[2].name == "mine" ? nullptr : "wrong order";
}

const char* check_mods_plugin_is_not_loaded_twice()
{
    const PluginFolder own{"mine", "m", true}, mod{"mod", "x"};
    LoadedPluginFiles loaded;
    if (loaded.skip(own, "m/Quit.asi"))
        return "skipped before anything was loaded";
    loaded.add("x/Quit.asi");
    if (!loaded.skip(own, "m/QUIT.ASI"))
        return "loaded a second time";
    if (loaded.skip(own, "m/Other.asi"))
        return "another plugin was skipped";
    return loaded.skip(mod, "y/Quit.asi") ? "a mod's plugin was skipped" : nullptr;
}
}

extern "C" const char* vise_plugin_folder_test(const char* name)
{
    const auto is = [name](const char* s) { return std::strcmp(name, s) == 0; };
    if (is("only_plugins_by_name")) return check_only_plugins_by_name();
    if (is("missing_folder_is_empty")) return check_missing_folder_is_empty();
    if (is("own_folder_is_last")) return check_own_folder_is_last();
    if (is("mods_plugin_is_not_loaded_twice")) return check_mods_plugin_is_not_loaded_twice();
    return "unknown test";
}
