#include "stock_document.hpp"
#include "xml_patch_store.hpp"
#include <array>
#include <chrono>
#include <cstdlib>
#include <cstring>
#include <iostream>

namespace {
using namespace vise_vfs;
using Handle = std::int64_t;
struct Cursor : FiDeviceObject {
    std::array<void*, kFiDeviceVtableSlotCount> methods{};
    std::string source = "<Root><Name>one</Name></Root>";
    int opens{}, closes{}, reads{}, offset{}, delta{};
    int max_chunk = 2;
    Handle handle = 0;
    bool fail_close{};
    Cursor() {
        // Independent expected device layout. No bulk or 64-bit size entry.
        vtable = methods.data();
        methods.at(4) = reinterpret_cast<void*>(&open);
        methods.at(10) = reinterpret_cast<void*>(&next);
        methods.at(17) = reinterpret_cast<void*>(&close);
        methods.at(19) = reinterpret_cast<void*>(&size);
    }
    static Handle open(FiDeviceObject* self, const char*, bool ro) {
        auto& c = *static_cast<Cursor*>(self);
        ++c.opens;
        c.offset = 0;
        return ro ? c.handle : -1;
    }
    static std::int32_t size(FiDeviceObject* self, Handle) {
        auto& c = *static_cast<Cursor*>(self);
        return static_cast<int>(c.source.size()) + c.delta;
    }
    static std::int32_t next(FiDeviceObject* self, Handle h, void* dst, std::int32_t n) {
        auto& c = *static_cast<Cursor*>(self);
        ++c.reads;
        if (!dst || h != c.handle || n <= 0 || n > (1<<20)) std::abort();
        if (c.max_chunk == -2) return n + 1;
        if (c.max_chunk == -3) throw 1;
        if (c.max_chunk == -1) return -1;
        const int got = (std::min)({n, c.max_chunk, static_cast<int>(c.source.size()) - c.offset});
        std::memcpy(dst, c.source.data() + c.offset, static_cast<std::size_t>(got));
        c.offset += got;
        return got;
    }
    static std::int32_t close(FiDeviceObject* self, Handle) {
        auto& c = *static_cast<Cursor*>(self);
        ++c.closes;
        if (c.fail_close) throw 1;
        return 0;
    }
};
void check(bool ok, const char* message) {
    if (!ok) {
        std::cerr << message << '\n';
        std::exit(1);
    }
}
void read_case(Cursor& c, bool success, int closes = 1) {
    std::string result("old");
    const char* why = nullptr;
    bool ok = false;
    try {
        ok = read_open_file(&c, "common:/fixture.meta", 2u << 20u, result, why);
    } catch (int) { check(c.max_chunk == -3, "unexpected callback throw"); }
    check(ok == success && c.closes == closes, "wrong read/close outcome");
    check(ok ? (result == c.source && !why) : (result.empty() && why != nullptr), "partial output");
}
void store_cases() {
    namespace fs = std::filesystem;
    const auto temp = fs::temp_directory_path() /
        ("forge-test-" + std::to_string(std::chrono::steady_clock::now().time_since_epoch().count()));
    check(fs::create_directory(temp), "temp directory");
    fs::create_directory(temp / "patches");
    const auto patch = temp / "patches" / "vehicle.vpatch.json";
    const auto write_patch = [&](const char* path) {
        std::ofstream(patch) << R"({"schema":"vise.xml_patch.v1","mod":"vehicle-forge","target":"common:/data/test.meta","ops":[{"op":"set_text","path":")"
                             << path << R"(","value":"new"}]})";
    };
    write_patch("Root/Name");
    const char* key = "common:/data/test.meta";
    VfsIndex index;
    XmlPatchStore store;
    check(store.scan(temp).files_ok == 1, "scan");
    const char* base = "<Root><Name>one</Name></Root>";
    auto result = store.publish_merged(temp, index, key, base, "stock");
    check(result.status == PatchPublishStatus::Published, "complete document");
    const fs::path file = fs::path(std::u8string_view(
        reinterpret_cast<const char8_t*>(result.cache_utf8.data()), result.cache_utf8.size()));
    const auto len = fs::file_size(file);
    std::ofstream(file, std::ios::binary) << std::string(static_cast<size_t>(len), 'x');
    (void)store.scan(temp);
    result = store.publish_merged(temp, index, key, base, "stock");
    check(result.status == PatchPublishStatus::Published, "refresh");
    std::ifstream in(file, std::ios::binary);
    std::string text((std::istreambuf_iterator<char>(in)), {});
    in.close();
    check(text.find(">new<") != std::string::npos, "corrupt equal-sized cache reused");
    write_patch("Root/Missing");
    (void)store.scan(temp);
    result = store.publish_merged(temp, index, key, base, "stock");
    check(result.status != PatchPublishStatus::Published &&
          store.action_for(key) == PatchTargetAction::ForceStock, "missing edit reported success");
    write_patch("Root/Name");
    (void)store.scan(temp);
    check(store.publish_merged(temp, index, key, base, "stock").status ==
          PatchPublishStatus::Published, "recovery after rescan");
    fs::remove_all(temp);
}
}
int main() {
    for (auto slot : {4u, 10u, 17u, 19u}) {
        Cursor c;
        c.methods[slot] = nullptr;
        read_case(c, false, 0);
        check(!c.opens, "incomplete device was opened");
    }
    { Cursor c; read_case(c, true); check(c.reads > 1, "missing split read"); }
    { Cursor c; c.handle = -1; read_case(c, false, 0); }
    { Cursor c; c.handle = -2; read_case(c, false, 0); }
    { Cursor c; c.source.clear(); read_case(c, false); }
    { Cursor c; c.delta = 3; read_case(c, false); }
    { Cursor c; c.delta = 1 << 24; read_case(c, false); }
    { Cursor c; c.source.resize(1100000); c.max_chunk = 1100000; read_case(c, true); }
#ifdef _WIN32
    // PengVIn: no -3 (a read that throws C++): clang 23 ends the program there from /O1 on, and no function of the title's
    // throws C++ on Windows.
    for (int n : {-1, -2}) {
#else
    for (int n : {-1, -2, -3}) {
#endif
        Cursor c; c.max_chunk = n; read_case(c, false); }
    { Cursor c; c.fail_close = true; read_case(c, false); }
    store_cases();
    return 0; // ReVISE: main() is renamed, and only a real main() may leave this out
}
