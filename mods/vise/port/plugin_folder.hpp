// What to load from folders of Windows plugins (.asi): those of installed mods and the player's own (user-plugins).
#pragma once
#include <algorithm>
#include <filesystem>
#include <set>
#include <string>
#include <system_error>
#include <vector>

namespace vise::port {
struct PluginFolder {
    std::string name;
    std::filesystem::path dir;
    bool own = false; // the player's own folder
};

/// The player's own folder after those of mods, which else keep their order.
inline void mods_first(std::vector<PluginFolder>& folders)
{
    std::stable_partition(folders.begin(), folders.end(), [](const PluginFolder& f) { return !f.own; });
}

/// A file name as Windows compares it, for the ASCII part.
inline std::u8string folded_name(const std::filesystem::path& file)
{
    std::u8string name = file.filename().u8string();
    for (char8_t& c : name)
        if (c >= u8'A' && c <= u8'Z')
            c = static_cast<char8_t>(c - u8'A' + u8'a');
    return name;
}

/// The plugins right inside `dir`, by name. Not those in folders in it.
inline std::vector<std::filesystem::path> plugin_files(const std::filesystem::path& dir)
{
    std::vector<std::filesystem::path> files;
    std::error_code ec;
    for (std::filesystem::directory_iterator it(dir, ec), end; !ec && it != end; it.increment(ec)) {
        std::error_code file_ec;
        if (folded_name(it->path()).ends_with(u8".asi") && it->is_regular_file(file_ec))
            files.push_back(it->path());
    }
    std::sort(files.begin(), files.end());
    return files;
}

/// The plugins loaded so far. One that a mod brings is not loaded again from the player's folder: two copies of a
/// plugin would do everything twice.
class LoadedPluginFiles {
public:
    void add(const std::filesystem::path& file) { names_.insert(folded_name(file)); }
    bool skip(const PluginFolder& folder, const std::filesystem::path& file) const
    {
        return folder.own && names_.contains(folded_name(file));
    }

private:
    std::set<std::u8string> names_;
};
} // namespace vise::port
