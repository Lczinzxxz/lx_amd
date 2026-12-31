#include "menu_settings.hpp"

#include <array>
#include <cstdio>
#include <filesystem>
#include <fstream>
#include <string>
#include <string_view>

namespace {

int g_failures = 0;

void check(bool cond, const char* expr, int line) {
    if (!cond) {
        std::fprintf(stderr, "[FAIL] toggle_key_tests.cpp:%d: %s\n", line, expr);
        ++g_failures;
    }
}

#define CHECK(expr) check(static_cast<bool>(expr), #expr, __LINE__)

struct ScopedTempDir {
    std::filesystem::path path;
    explicit ScopedTempDir(std::string_view suffix) {
        std::error_code ec;
        path = std::filesystem::temp_directory_path(ec) / ("vise_toggle_key_" + std::string(suffix));
        std::filesystem::remove_all(path, ec);
        std::filesystem::create_directories(path, ec);
    }
    ~ScopedTempDir() {
        std::error_code ec;
        std::filesystem::remove_all(path, ec);
    }
};

void test_labels_and_allowlist() {
    using vise_menu::kAllowedToggleKeyVks;
    using vise_menu::menu_toggle_key_label;

    CHECK(kAllowedToggleKeyVks.size() == 6u);
    CHECK(kAllowedToggleKeyVks[0] == 0x2D);
    CHECK(kAllowedToggleKeyVks[1] == 0x73);
    CHECK(kAllowedToggleKeyVks[2] == 0x74);
    CHECK(kAllowedToggleKeyVks[3] == 0x77);
    CHECK(kAllowedToggleKeyVks[4] == 0x78);
    CHECK(kAllowedToggleKeyVks[5] == 0x24);

    const int kAllowed[] = {0x2D, 0x73, 0x74, 0x77, 0x78, 0x24};
    for (int vk : kAllowed) {
        vise_menu::MenuSettings s{};
        s.toggle_vk = vk;
        CHECK(vise_menu::sanitize_menu_settings(s).toggle_vk == vk);
    }
    vise_menu::MenuSettings rejected{};
    rejected.toggle_vk = 0x75; // F6 is a quick hotkey, not a menu toggle.
    CHECK(vise_menu::sanitize_menu_settings(rejected).toggle_vk == 0x2D);
    rejected.toggle_vk = 0x76; // F7
    CHECK(vise_menu::sanitize_menu_settings(rejected).toggle_vk == 0x2D);

    CHECK(menu_toggle_key_label(0x2D, true) == "Insert");
    CHECK(menu_toggle_key_label(0, true) == "Insert");
    CHECK(menu_toggle_key_label(0x2D, false) == "Insert or F4");
    CHECK(menu_toggle_key_label(0, false) == "Insert or F4");
    CHECK(menu_toggle_key_label(0x73, false) == "F4 or Insert");
    CHECK(menu_toggle_key_label(0x73, true) == "F4 or Insert");
    CHECK(menu_toggle_key_label(0x74, false) == "F5");
    CHECK(menu_toggle_key_label(0x77, false) == "F8");
    CHECK(menu_toggle_key_label(0x77, true) == "F8");
    CHECK(menu_toggle_key_label(0x78, false) == "F9");
    CHECK(menu_toggle_key_label(0x78, true) == "F9");
    CHECK(menu_toggle_key_label(0x24, false) == "Home");
    CHECK(menu_toggle_key_label(0x11, false) == "Insert");
}

void test_key_pairs() {
    using vise_menu::menu_home_key_is_free;
    using vise_menu::menu_toggle_keys;

    CHECK((menu_toggle_keys(0x2D, true) == std::array<int, 2>{0x2D, 0x2D}));
    CHECK((menu_toggle_keys(0, true) == std::array<int, 2>{0x2D, 0x2D}));
    CHECK((menu_toggle_keys(0x2D, false) == std::array<int, 2>{0x2D, 0x73}));
    CHECK((menu_toggle_keys(0, false) == std::array<int, 2>{0x2D, 0x73}));
    CHECK((menu_toggle_keys(0x73, true) == std::array<int, 2>{0x73, 0x2D}));
    CHECK((menu_toggle_keys(0x73, false) == std::array<int, 2>{0x73, 0x2D}));
    CHECK((menu_toggle_keys(0x74, false) == std::array<int, 2>{0x74, 0x74}));
    CHECK((menu_toggle_keys(0x77, false) == std::array<int, 2>{0x77, 0x77}));
    CHECK((menu_toggle_keys(0x77, true) == std::array<int, 2>{0x77, 0x77}));
    CHECK((menu_toggle_keys(0x78, false) == std::array<int, 2>{0x78, 0x78}));
    CHECK((menu_toggle_keys(0x24, false) == std::array<int, 2>{0x24, 0x24}));
    CHECK((menu_toggle_keys(-1, false) == std::array<int, 2>{0x2D, 0x73}));
    CHECK((menu_toggle_keys(0x79, false) == std::array<int, 2>{0x79, 0x79}));

    CHECK(menu_home_key_is_free(0x2D));
    CHECK(menu_home_key_is_free(0x77));
    CHECK(menu_home_key_is_free(0x78));
    CHECK(!menu_home_key_is_free(0x24));
}

void test_kerosene_sibling_and_module_name() {
    using vise_menu::kerosene_asi_beside_module;
    using vise_menu::module_filename_is_vise_menu_asi;

    CHECK(module_filename_is_vise_menu_asi(L"vise-menu.asi"));
    CHECK(module_filename_is_vise_menu_asi(L"VISE-MENU.ASI"));
    CHECK(module_filename_is_vise_menu_asi(L"Vise-Menu.Asi"));
    CHECK(!module_filename_is_vise_menu_asi(L"vise-menu.asi "));
    CHECK(!module_filename_is_vise_menu_asi(L"vise-menu.dll"));
    CHECK(!module_filename_is_vise_menu_asi(L"vise_menu_ui_tests.exe"));
    CHECK(!module_filename_is_vise_menu_asi(L""));
    CHECK(!module_filename_is_vise_menu_asi(L"not-vise-menu.asi"));

    CHECK(!kerosene_asi_beside_module({}));
    CHECK(!kerosene_asi_beside_module(std::filesystem::path(L"Kerosene.asi")));

    ScopedTempDir dir("sibling");
    const auto module_file = dir.path / L"vise-menu.asi";
    {
        std::ofstream touch(module_file, std::ios::binary);
        CHECK(static_cast<bool>(touch));
    }
    CHECK(!kerosene_asi_beside_module(module_file));

    const auto decoy = dir.path / L"Kerosene.asi.txt";
    {
        std::ofstream touch(decoy, std::ios::binary);
        CHECK(static_cast<bool>(touch));
    }
    CHECK(!kerosene_asi_beside_module(module_file));

    std::error_code ec;
    const auto as_dir = dir.path / L"Kerosene.asi";
    std::filesystem::create_directory(as_dir, ec);
    CHECK(!ec);
    CHECK(!kerosene_asi_beside_module(module_file));
    std::filesystem::remove(as_dir, ec);

    const auto nested = dir.path / L"plugins";
    std::filesystem::create_directories(nested, ec);
    {
        std::ofstream touch(nested / L"Kerosene.asi", std::ios::binary);
        CHECK(static_cast<bool>(touch));
    }
    CHECK(!kerosene_asi_beside_module(module_file));

    {
        std::ofstream touch(dir.path / L"Kerosene.asi", std::ios::binary);
        CHECK(static_cast<bool>(touch));
        touch << "asi";
    }
    CHECK(kerosene_asi_beside_module(module_file));
    CHECK(kerosene_asi_beside_module(dir.path / L"other.asi"));

    // A symlink must not count as Kerosene sitting beside the plugin.
    const auto link = dir.path / L"link-dir";
    std::filesystem::remove(dir.path / L"Kerosene.asi", ec);
    std::filesystem::create_directory(link, ec);
    std::filesystem::create_directory_symlink(link, dir.path / L"Kerosene.asi", ec);
    if (!ec) {
        CHECK(!kerosene_asi_beside_module(module_file));
        std::filesystem::remove(dir.path / L"Kerosene.asi", ec);
    }
}

void test_one_arg_stays_insert_only_outside_the_plugin() {
    using vise_menu::menu_toggle_key_label;
    using vise_menu::menu_toggle_keys;
    // This binary is not vise-menu.asi, so the probe must not arm F4.
    vise_menu::probe_menu_toggle_kerosene_asi();
    CHECK((menu_toggle_keys(0x2D) == std::array<int, 2>{0x2D, 0x2D}));
    CHECK(menu_toggle_key_label(0x2D) == "Insert");
    CHECK(menu_toggle_key_label(0x77) == "F8");
    CHECK(menu_toggle_key_label(0x78) == "F9");
}

} // namespace

int main() {
    test_labels_and_allowlist();
    test_key_pairs();
    test_kerosene_sibling_and_module_name();
    test_one_arg_stays_insert_only_outside_the_plugin();
    if (g_failures != 0) {
        std::fprintf(stderr, "%d toggle-key check(s) failed\n", g_failures);
        return 1;
    }
    std::printf("toggle_key_tests ok\n");
    return 0;
}
