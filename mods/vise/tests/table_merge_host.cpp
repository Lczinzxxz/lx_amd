// Upstream's test plugins/vise-vfs/tests/table_merge_tests.cpp, unchanged, with its main() renamed so tests/table_merge.rs
// can run it. Its headers first, so the rename reaches only the test's own main().
#include "stream_index.hpp"
#include "table_merge.hpp"
#include <algorithm>
#include <csignal>
#include <cstdint>
#include <cstdio>
#include <cstring>
#include <filesystem>
#include <fstream>
#include <iterator>
#include <map>
#include <string>
#include <string_view>
#include <vector>

#define main vise_vfs_table_merge_tests_main
#include "../upstream/plugins/vise-vfs/tests/table_merge_tests.cpp"
#undef main

extern "C" int vise_vfs_table_merge_test() { return vise_vfs_table_merge_tests_main(); }
