// Upstream's vise-vfs test of `.needs` lists (plugins/vise-vfs/tests/stream_needs_tests.cpp, CMake target
// vise_vfs_stream_needs_tests), unchanged, with its main() renamed so tests/stream_needs.rs can run it.

// Its headers first, so the rename below reaches only the test's own main().
#include "stream_needs.hpp"
#include "../upstream/plugins/vise-textures/src/residency.hpp"

#include <cstdint>
#include <cstdio>
#include <filesystem>
#include <fstream>
#include <map>
#include <set>
#include <span>
#include <string>
#include <string_view>
#include <vector>

// Without a title a path is as long as it is; weak, for a program that also holds port/vfs_platform.cpp.
namespace vise_vfs::platform {
__attribute__((weak)) std::size_t title_path_bytes(const std::string& utf8_path) { return utf8_path.size(); }
}

#define main vise_vfs_stream_needs_tests_main
#include "../upstream/plugins/vise-vfs/tests/stream_needs_tests.cpp"
#undef main

extern "C" int vise_vfs_stream_needs_test() { return vise_vfs_stream_needs_tests_main(); }
