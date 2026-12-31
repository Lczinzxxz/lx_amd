// Upstream's vise-vfs test of stock files (plugins/vise-vfs/tests/stock_document_tests.cpp), with its main()
// renamed so tests/stock_document.rs can run it. Its headers first, so the rename reaches only the test's own main().
#include "stock_document.hpp"
#include "xml_patch_store.hpp"
#include <array>
#include <chrono>
#include <cstdlib>
#include <cstring>
#include <iostream>

namespace vise_vfs::platform {
// Without a title a path stays as it is; weak, for a program that also holds port/vfs_platform.cpp.
[[gnu::weak]] bool to_title_path(std::string&) { return true; }
} // namespace vise_vfs::platform

#define main vise_vfs_stock_document_tests_main
#include "../upstream/plugins/vise-vfs/tests/stock_document_tests.cpp"
#undef main

extern "C" int vise_vfs_stock_document_test() { return vise_vfs_stock_document_tests_main(); }
