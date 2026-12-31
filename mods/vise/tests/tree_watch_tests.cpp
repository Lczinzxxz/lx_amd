#include "tree_watch.hpp"

#include <chrono>
#include <cstdint>
#include <cstring>
#include <fstream>
#include <string>
#include <thread>

namespace {
namespace fs = std::filesystem;
using vise::port::TreeWatch;

struct Folder {
    fs::path path;
    explicit Folder(const char* name)
        : path(fs::temp_directory_path() /
               ("revise-tree-" + std::string(name) + "-" +
                std::to_string(std::chrono::steady_clock::now().time_since_epoch().count())))
    {
        fs::create_directories(path / "lib" / "deep");
        fs::create_directories(path / ".data");
        write("lib/deep/one.luau");
    }
    ~Folder()
    {
        std::error_code ec;
        fs::remove_all(path, ec);
    }
    void write(const char* name) const { std::ofstream(path / name, std::ios::app) << "x"; }
};

// How many of `frames` frames of 1/60 s are looks.
int looks(TreeWatch& watch, const fs::path& path, int frames)
{
    int count = 0;
    for (int i = 0; i < frames; ++i)
        count += watch.due(path, 1.0 / 60.0) ? 1 : 0;
    return count;
}

bool looks_soon(TreeWatch& watch, const fs::path& path)
{
    for (int i = 0; i < 100; ++i) {
        // No time goes by for the watch: only a change can make it look.
        if (watch.due(path, 0.0))
            return true;
        std::this_thread::sleep_for(std::chrono::milliseconds(20));
    }
    return false;
}

const char* check_quiet_folder_is_left_alone()
{
    Folder f("quiet");
    TreeWatch watch;
    if (looks(watch, f.path, 120) != 120)
        return "did not look at the start";
    looks(watch, f.path, 120);
    // Ten seconds between two looks of 0.6 s.
    const int n = looks(watch, f.path, 60 * 60);
    return n > 0 && n < 60 * 5 ? nullptr : "looked as often as before, or never";
}

const char* check_change_below_is_seen()
{
    Folder f("change");
    TreeWatch watch;
    looks(watch, f.path, 300);
    if (watch.due(f.path, 0.0))
        return "still looks before the change";
    f.write("lib/deep/one.luau");
    if (!looks_soon(watch, f.path))
        return "an edit two folders down was missed";
    if (looks(watch, f.path, 120) != 120)
        return "stopped before the edit had settled";
    looks(watch, f.path, 120);
    if (watch.due(f.path, 0.0))
        return "never stopped looking";
    f.write("lib/two.luau");
    return looks_soon(watch, f.path) ? nullptr : "the second change was missed";
}

const char* check_saved_data_does_not_count()
{
    Folder f("data");
    TreeWatch watch;
    looks(watch, f.path, 300);
    for (int i = 0; i < 5; ++i) {
        f.write(".data/script.json");
        std::this_thread::sleep_for(std::chrono::milliseconds(20));
        if (watch.due(f.path, 0.0))
            return "looked because a script saved its data";
    }
    f.write("new.luau");
    return looks_soon(watch, f.path) ? nullptr : "a script after saved data was missed";
}

const char* check_no_folder_means_always()
{
    Folder f("none");
    TreeWatch watch;
    const auto later = f.path / "later";
    if (looks(watch, later, 1000) != 1000)
        return "did not look although nothing is watched";
    fs::create_directories(later);
    looks(watch, later, 600);
    return watch.due(later, 0.0) ? "the folder is not watched once it is there" : nullptr;
}
}

extern "C" const char* vise_tree_watch_test(const char* name)
{
    const auto is = [name](const char* s) { return std::strcmp(name, s) == 0; };
    if (is("quiet_folder_is_left_alone")) return check_quiet_folder_is_left_alone();
    if (is("change_below_is_seen")) return check_change_below_is_seen();
    if (is("saved_data_does_not_count")) return check_saved_data_does_not_count();
    if (is("no_folder_means_always")) return check_no_folder_means_always();
    return "unknown test";
}
