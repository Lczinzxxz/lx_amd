// Upstream's vise-menu portable unit test (plugins/vise-menu/tests/menu_portable_unit_tests.cpp, CMake target
// vise_menu_portable_unit_tests: World Chaos logic), unchanged, with its main() renamed so tests/menu_unit.rs
// can run it.

// Its headers first, so the rename below reaches only the test's own main().
#include <algorithm>
#include <array>
#include <cmath>
#include <cstddef>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <limits>
#include <string>
#include <string_view>

#include <cstring>
#include <filesystem>
#include <vector>

#include "world_chaos_logic.hpp"
#include "menu_settings.hpp"
#include "scarlett_runtime.hpp"

#define main vise_menu_portable_unit_tests_main
#include "../upstream/plugins/vise-menu/tests/menu_portable_unit_tests.cpp"
#undef main

extern "C" int vise_menu_portable_unit_tests()
{
    return vise_menu_portable_unit_tests_main();
}

// VISE #648 and #664: the self toggles are kept in the settings file, and paint slots of emergency vehicles are read.
extern "C" int vise_menu_settings_and_slots_tests()
{
    int failed = 0;
    const auto check = [&failed](bool ok, const char* what) {
        if (!ok) {
            std::fprintf(stderr, "failed: %s\n", what);
            ++failed;
        }
    };
    vise_menu::MenuSettingsStore store{std::filesystem::path("unused.json")};
    vise_menu::MenuProfileData data;
    data.prefs.never_drown = true;
    data.prefs.no_restricted_areas = true;
    store.set_data(data);
    vise_menu::MenuProfileData back;
    check(vise_menu::MenuSettingsStore::parse_json(store.serialize_json(), back), "the settings can be read again");
    check(back.prefs.never_drown && back.prefs.no_restricted_areas, "toggles that were on are on");
    check(!back.prefs.infinite_health && !back.prefs.bulletproof, "the others are off");
    check(!vise_menu::MenuSettings{}.script_windows && !back.ui.script_windows, "script windows are hidden at first");
    data.ui.script_windows = true;
    store.set_data(data);
    check(vise_menu::MenuSettingsStore::parse_json(store.serialize_json(), back) && back.ui.script_windows,
          "script windows that were turned on stay on");
    check(vise_menu::MenuSettings{}.spawn_without_tracker && back.ui.spawn_without_tracker, "spawned cars have no tracker at first");
    data.ui.spawn_without_tracker = false;
    store.set_data(data);
    check(vise_menu::MenuSettingsStore::parse_json(store.serialize_json(), back) && !back.ui.spawn_without_tracker,
          "the tracker switch that was turned off stays off");
    vise_menu::MenuProfileData old;
    std::string older = store.serialize_json();
    for (const char* key : {"\"never_drown\"", "\"no_restricted_areas\""}) {
        const std::size_t at = older.find(key);
        check(at != std::string::npos, "the file names the toggle");
        if (at != std::string::npos) {
            older.erase(at, older.find('\n', at) + 1u - at);
        }
    }
    check(vise_menu::MenuSettingsStore::parse_json(older, old) && !old.prefs.never_drown && !old.prefs.no_restricted_areas,
          "a file from before these toggles turns nothing on");

    std::array<std::uint8_t, 0x28 + 16> image{};
    const std::uint32_t header[3] = {2u, 2u, 8u};
    const std::uint64_t wide[2] = {0x1111u, 0xFFFFFFFF00002222u};
    std::memcpy(image.data() + 0x08, header, sizeof(header));
    std::memcpy(image.data() + 0x28, wide, sizeof(wide));
    std::vector<std::uint32_t> hashes;
    check(vise_menu::scarlett::collect_managed_slot_hashes(image.data(), image.size(), hashes) &&
              hashes == std::vector<std::uint32_t>{0x1111u, 0x2222u},
          "a wide slot is read");
    check(!vise_menu::scarlett::collect_managed_slot_hashes(image.data(), image.size() - 1u, hashes),
          "a slot that is too short is not");
    return failed;
}
