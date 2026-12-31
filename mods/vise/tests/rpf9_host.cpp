// Upstream's test plugins/vise-vfs/tests/rpf9_tests.cpp, unchanged, with its main() renamed so tests/table_merge.rs
// can run it. Its headers first, so the rename reaches only the test's own main().
#include "rpf9.hpp"
#include "table_merge.hpp"
#include <algorithm>
#include <cstdint>
#include <cstdio>
#include <cstring>
#include <filesystem>
#include <fstream>
#include <string>
#include <string_view>
#include <vector>

#define main vise_vfs_rpf9_tests_main
#include "../upstream/plugins/vise-vfs/tests/rpf9_tests.cpp"
#undef main

extern "C" int vise_vfs_rpf9_test() { return vise_vfs_rpf9_tests_main(); }
