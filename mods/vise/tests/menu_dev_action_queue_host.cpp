// Upstream's vise-menu dev action queue test (plugins/vise-menu/tests/dev_action_queue_tests.cpp, CMake target
// vise_menu_dev_action_queue_tests), unchanged, with its main() renamed so tests/menu_unit.rs can run it.

// Its headers first, so the rename below reaches only the test's own main().
#include <array>
#include <cstddef>
#include <cstdint>
#include <cstdio>
#include <cstring>
#include <mutex>
#include <string>
#include <string_view>
#include <thread>
#include <vector>

#include "dev_action_queue.hpp"

#define main vise_menu_dev_action_queue_tests_main
#include "../upstream/plugins/vise-menu/tests/dev_action_queue_tests.cpp"
#undef main

extern "C" int vise_menu_dev_action_queue_tests()
{
    return vise_menu_dev_action_queue_tests_main();
}
