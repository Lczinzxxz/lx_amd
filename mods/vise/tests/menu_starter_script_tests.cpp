// VISE Menu's "Create Starter Script" (LuauScriptManager::create_starter_script): on PengVIn the script is saved in the
// player's own scripts folder, as the folder VISE runs scripts from is emptied at each launch.

#include <cstddef>
#include <cstdio>
#include <cstdlib>
#include <filesystem>
#include <fstream>
#include <iterator>
#include <string>

#ifdef _WIN32
#include <process.h>
#define getpid _getpid
#else
#include <unistd.h>
#endif

#include "luau_script_manager.hpp"

// Runs a script in the bundled Luau VM (tests/phone_folder_host.cpp): `cases` gives a function that starts it with
// run_folder_script(). Null when it passes.
extern "C" const char* vise_phone_folder_test(const char* name, const char* cases, std::size_t cases_len,
                                              const char* folder, std::size_t folder_len);

namespace {

namespace fs = std::filesystem;

int g_failures = 0;

void check(bool cond, const char* expr, int line)
{
    if (!cond) {
        std::fprintf(stderr, "menu_starter_script_tests:%d: FAILED: %s\n", line, expr);
        ++g_failures;
    }
}

#define CHECK(expr) check((expr), #expr, __LINE__)

struct Folder {
    fs::path root;

    explicit Folder(const char* name)
        : root(fs::temp_directory_path() /
               ("vise-starter-script-" + std::to_string(::getpid()) + "-" + name))
    {
        fs::remove_all(root);
        fs::create_directories(root / "scripts");
    }
    ~Folder()
    {
        std::error_code ec;
        fs::remove_all(root, ec);
    }
};

std::string read(const fs::path& path)
{
    std::ifstream in(path, std::ios::binary);
    return {std::istreambuf_iterator<char>(in), {}};
}

void test_saved_in_own_folder_and_runs_at_once()
{
    const Folder f("own");
    const vise_menu::LuauScriptManager mgr(f.root / "scripts", f.root / "user-scripts");
    const auto made = mgr.create_starter_script();
    CHECK(made.ok);
    CHECK(made.message == "Created starter script: user-scripts/starter_demo.luau");
    const auto text = read(f.root / "user-scripts/starter_demo.luau");
    CHECK(!text.empty());
    CHECK(text == read(f.root / "scripts/starter_demo.luau"));
    CHECK(mgr.scan().active_count == 1u);
}

void test_the_script_runs()
{
    const Folder f("runs");
    CHECK(vise_menu::LuauScriptManager(f.root / "scripts").create_starter_script().ok);
    const auto script = read(f.root / "scripts/starter_demo.luau");
    // Only what the script uses, so a call VISE does not have fails.
    const std::string cases = R"(
return function()
    local lines, tick = 0, nil
    vise = { log = function(text: string) lines += 1 end, on_tick = function(f) tick = f end }
    run_folder_script()
    assert(lines == 1, "nothing logged at load")
    tick(11)
    assert(lines == 2, "nothing logged by the tick")
end
)";
    const char* why = vise_phone_folder_test("", cases.data(), cases.size(), script.data(), script.size());
    if (why)
        std::fprintf(stderr, "starter_demo.luau: %s\n", why);
    CHECK(why == nullptr);
}

void test_never_replaces_the_players_script()
{
    const Folder f("kept");
    fs::create_directories(f.root / "user-scripts");
    // In the player's folder only, as before VISE has copied it.
    std::ofstream(f.root / "user-scripts/starter_demo.luau") << "-- mine";
    const vise_menu::LuauScriptManager mgr(f.root / "scripts", f.root / "user-scripts");
    CHECK(mgr.create_starter_script().ok);
    CHECK(read(f.root / "user-scripts/starter_demo.luau") == "-- mine");
    CHECK(fs::is_regular_file(f.root / "user-scripts/starter_demo_2.luau"));
}

void test_own_folder_may_be_a_link()
{
    const Folder f("link");
    fs::create_directories(f.root / "elsewhere");
#ifdef _WIN32 // a symbolic link needs developer mode there, a junction does not
    const auto junction = L"mklink /J \"" + (f.root / "user-scripts").make_preferred().wstring() + L"\" \"" +
                          (f.root / "elsewhere").make_preferred().wstring() + L"\" >nul";
    CHECK(_wsystem(junction.c_str()) == 0);
#else
    fs::create_directory_symlink(f.root / "elsewhere", f.root / "user-scripts");
#endif
    const vise_menu::LuauScriptManager mgr(f.root / "scripts", f.root / "user-scripts");
    CHECK(mgr.create_starter_script().ok);
    CHECK(fs::is_regular_file(f.root / "elsewhere/starter_demo.luau"));
}

void test_a_failed_save_leaves_no_copy_that_would_be_lost()
{
    const Folder f("failed");
    std::ofstream(f.root / "user-scripts") << "not a folder";
    const vise_menu::LuauScriptManager mgr(f.root / "scripts", f.root / "user-scripts");
    CHECK(!mgr.create_starter_script().ok);
    CHECK(!fs::exists(f.root / "scripts/starter_demo.luau"));
}

void test_without_an_own_folder_as_upstream()
{
    const Folder f("upstream");
    const vise_menu::LuauScriptManager mgr(f.root / "scripts");
    CHECK(mgr.create_starter_script().message == "Created starter script: starter_demo.luau");
    CHECK(fs::is_regular_file(f.root / "scripts/starter_demo.luau"));
}

} // namespace

extern "C" int vise_menu_starter_script_tests()
{
    g_failures = 0;
    test_saved_in_own_folder_and_runs_at_once();
    test_the_script_runs();
    test_never_replaces_the_players_script();
    test_own_folder_may_be_a_link();
    test_a_failed_save_leaves_no_copy_that_would_be_lost();
    test_without_an_own_folder_as_upstream();
    return g_failures == 0 ? 0 : 1;
}
