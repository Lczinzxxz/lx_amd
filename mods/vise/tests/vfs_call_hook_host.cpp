// Cases for tests/vfs_call_hook.rs: vise-vfs's one-call hook (port/vfs_platform.cpp CallHook, upstream's
// vise::core::CallHook) on a real call instruction, against a fake PengVIn host. The platform file is built
// in here under other names, so its host is this file's.
#define pengvin_vise_host vise_vfs_test_host
#define pengvin_vise_menu_extension vise_vfs_test_menu_extension
#define vise_vfs vise_vfs_under_test
#include "../port/vfs_platform.cpp"

#include <vfs_index.hpp>
#include <xml_patch_store.hpp>

#include <filesystem>
#include <fstream>
#include <mutex>
#include <string>

#include <sys/mman.h>
#include <unistd.h>

namespace {

using vise_vfs_under_test::platform::CallHook;

std::string g_failure;

#define CHECK(cond)                                                                              \
    do {                                                                                         \
        if (!(cond)) {                                                                           \
            g_failure = std::string(__FILE__) + ":" + std::to_string(__LINE__) + ": " #cond;     \
            return false;                                                                        \
        }                                                                                        \
    } while (0)

pengvin_host_api_t g_host{};
uint8_t* g_pages = nullptr; // the "title": page 0 code, page 1 handed out as the near block
uint32_t g_patch_answer = PENGVIN_CODE_OK;
uint32_t g_near_allocs = 0u;
uint32_t g_near_frees = 0u;
bool g_protect_ok = true;

using HandleFn = void (VISE_GAME_CALL*)(uint32_t* out, uint32_t slot);

void VISE_GAME_CALL title_get_handle(uint32_t* out, uint32_t slot) { *out = slot + 1u; }

std::atomic<void*> g_original{nullptr};

void VISE_GAME_CALL detour(uint32_t* out, uint32_t slot)
{
    reinterpret_cast<HandleFn>(g_original.load())(out, slot);
    *out += 1000u;
}

uintptr_t fake_near_alloc(uintptr_t, size_t, uint32_t access)
{
    ++g_near_allocs;
    return access == 0x04u ? reinterpret_cast<uintptr_t>(g_pages + 4096) : 0u;
}

bool fake_near_protect(uintptr_t, uintptr_t, size_t, uint32_t access) { return g_protect_ok && access == 0x20u; }

bool fake_near_free(uintptr_t, uintptr_t)
{
    ++g_near_frees;
    return true;
}

uint32_t fake_patch_paused(uintptr_t, const pengvin_code_patch_t* patches, size_t count, uint32_t)
{
    if (g_patch_answer != PENGVIN_CODE_OK)
        return g_patch_answer;
    for (size_t i = 0; i < count; ++i) {
        auto* const site = reinterpret_cast<uint8_t*>(patches[i].addr);
        if (std::memcmp(site, patches[i].expected, patches[i].len) != 0)
            return PENGVIN_CODE_MISMATCH;
        std::memcpy(site, patches[i].bytes, patches[i].len);
    }
    return PENGVIN_CODE_OK;
}

bool fake_read(uintptr_t addr, uint8_t* dst, size_t len)
{
    std::memcpy(dst, reinterpret_cast<const void*>(addr), len);
    return true;
}

constexpr size_t kSite = 4u;       // sub rsp, 0x28 is 4 bytes
constexpr size_t kFunction = 64u;  // the called function: a jump to title_get_handle
std::array<uint8_t, 5> g_call{};

bool reset()
{
    if (g_pages == nullptr) {
        void* const pages = mmap(nullptr, 8192u, PROT_READ | PROT_WRITE | PROT_EXEC,
                                 MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
        if (pages == MAP_FAILED)
            return false;
        g_pages = static_cast<uint8_t*>(pages);
    }
    std::memset(g_pages, 0xCC, 8192u);
    const int32_t rel = static_cast<int32_t>(kFunction - (kSite + 5u));
    g_call[0] = 0xE8u;
    std::memcpy(g_call.data() + 1u, &rel, sizeof(rel));
    const uint8_t enter[] = {0x48, 0x83, 0xEC, 0x28};       // sub rsp, 0x28
    const uint8_t leave[] = {0x48, 0x83, 0xC4, 0x28, 0xC3}; // add rsp, 0x28; ret
    std::memcpy(g_pages, enter, sizeof(enter));
    std::memcpy(g_pages + kSite, g_call.data(), g_call.size());
    std::memcpy(g_pages + kSite + g_call.size(), leave, sizeof(leave));
    const uint8_t jump[] = {0xFF, 0x25, 0, 0, 0, 0};
    const auto target = reinterpret_cast<uintptr_t>(&title_get_handle);
    std::memcpy(g_pages + kFunction, jump, sizeof(jump));
    std::memcpy(g_pages + kFunction + sizeof(jump), &target, sizeof(target));

    g_host = pengvin_host_api_t{};
    g_host.size = sizeof(g_host);
    g_host.memory.read = &fake_read;
    g_host.code.near_alloc = &fake_near_alloc;
    g_host.code.near_protect = &fake_near_protect;
    g_host.code.near_free = &fake_near_free;
    g_host.code.patch_paused = &fake_patch_paused;
    g_patch_answer = PENGVIN_CODE_OK;
    g_near_allocs = g_near_frees = 0u;
    g_protect_ok = true;
    g_original.store(nullptr);
    return true;
}

uintptr_t site() { return reinterpret_cast<uintptr_t>(g_pages + kSite); }

uint32_t call_title(uint32_t slot)
{
    uint32_t out = 0u;
    reinterpret_cast<HandleFn>(g_pages)(&out, slot);
    return out;
}

bool the_call_goes_through_the_detour_and_back()
{
    CHECK(reset());
    CHECK(call_title(5u) == 6u);
    CallHook hook;
    CHECK(hook.install(site(), reinterpret_cast<uintptr_t>(&detour), g_call, g_original));
    CHECK(hook.installed());
    CHECK(g_original.load() == g_pages + kFunction);
    CHECK(call_title(5u) == 1006u);
    CHECK(!hook.install(site(), reinterpret_cast<uintptr_t>(&detour), g_call, g_original)); // once
    CHECK(hook.uninstall());
    CHECK(!hook.installed());
    CHECK(std::memcmp(g_pages + kSite, g_call.data(), g_call.size()) == 0);
    CHECK(call_title(5u) == 6u);
    CHECK(g_original.load() != nullptr); // for a call already on its way
    CHECK(hook.uninstall());
    // Again, on the stub it kept.
    CHECK(hook.install(site(), reinterpret_cast<uintptr_t>(&detour), g_call, g_original));
    CHECK(call_title(7u) == 1008u);
    CHECK(g_near_allocs == 1u && g_near_frees == 0u);
    CHECK(hook.uninstall());
    return true;
}

bool a_refused_install_leaves_the_call_alone()
{
    CHECK(reset());
    const auto to = reinterpret_cast<uintptr_t>(&detour);
    CallHook hook;
    auto other = g_call;
    other[1] ^= 0x10u;
    CHECK(!hook.install(site(), to, other, g_original)); // other bytes than the title's
    CHECK(g_near_allocs == 0u && g_original.load() == nullptr);
    g_protect_ok = false;
    CHECK(!hook.install(site(), to, g_call, g_original));
    CHECK(g_near_frees == 1u);
    g_protect_ok = true;
    g_patch_answer = PENGVIN_CODE_BUSY;
    CHECK(!hook.install(site(), to, g_call, g_original));
    CHECK(!hook.installed());
    CHECK(call_title(1u) == 2u);
    g_patch_answer = PENGVIN_CODE_OK;
    CHECK(hook.install(site(), to, g_call, g_original));
    g_patch_answer = PENGVIN_CODE_BUSY; // still in: the hook says so
    CHECK(!hook.uninstall());
    CHECK(hook.installed());
    g_patch_answer = PENGVIN_CODE_OK;
    CHECK(hook.uninstall());
    // A host that ends before the code table (mod ABI before 1.6).
    CHECK(reset());
    g_host.size = offsetof(pengvin_host_api_t, code);
    CallHook old_host;
    CHECK(!old_host.install(site(), to, g_call, g_original));
    CHECK(old_host.uninstall());
    return true;
}

size_t same_path(uintptr_t, pengvin_utf8_t host_path, uint8_t* out, size_t out_len)
{
    if (out != nullptr && host_path.len <= out_len)
        std::memcpy(out, host_path.data, host_path.len);
    return host_path.len;
}

// mods/textures belongs to vise-textures and mods/stream to the stream index: files there are no loose overrides,
// and on their own must not bring in the title's file device hook.
bool texture_files_are_no_loose_overrides()
{
    namespace fs = std::filesystem;
    g_host = pengvin_host_api_t{};
    g_host.size = sizeof(g_host);
    g_host.session.to_title_path = &same_path;
    const fs::path mods = fs::temp_directory_path() / ("vise-vfs-index-" + std::to_string(getpid()));
    struct Remove {
        const fs::path& dir;
        ~Remove() { std::error_code ec; fs::remove_all(dir, ec); }
    } remove{mods};
    const auto add = [&](const char* rel) {
        fs::create_directories((mods / rel).parent_path());
        std::ofstream(mods / rel) << "x";
    };
    add("textures/bag/a.dgtex");
    add("stream/addon/a.zdr");
    vise_vfs_under_test::VfsIndex index;
    CHECK(index.scan(mods).file_count == 0u);
    add("common/data/textures/a.meta"); // only the folder right under mods/
    CHECK(index.scan(mods).file_count == 1u);
    return true;
}

size_t prefixed_title_path(uintptr_t, pengvin_utf8_t host_path, uint8_t* out, size_t out_len)
{
    const size_t total = 2u + host_path.len;
    if (out != nullptr && total <= out_len) {
        out[0] = 'Z';
        out[1] = ':';
        std::memcpy(out + 2u, host_path.data, host_path.len);
    }
    return total;
}

// Loose XML bases must keep their Linux host path (for read_loose_base), while the live VfsIndex
// entries (both scanned loose files and materialized .vise_cache XML files) must hold the title path.
bool xml_patch_maps_title_paths_and_reads_host_loose_base()
{
    namespace fs = std::filesystem;
    g_host = pengvin_host_api_t{};
    g_host.size = sizeof(g_host);
    g_host.session.to_title_path = &prefixed_title_path;
    const fs::path mods = fs::temp_directory_path() / ("vise-vfs-xml-" + std::to_string(getpid()));
    struct Remove {
        const fs::path& dir;
        ~Remove() { std::error_code ec; fs::remove_all(dir, ec); }
    } remove{mods};
    fs::create_directories(mods / "common" / "data");
    fs::create_directories(mods / "patches" / "demo");
    {
        std::ofstream f(mods / "common" / "data" / "handling.meta");
        f << "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n"
             "<CHandlingDataMgr><HandlingData>"
             "<Item type=\"CHandlingData\"><handlingName>TESTCAR</handlingName>"
             "<fMass value=\"1000.000000\"/></Item>"
             "</HandlingData></CHandlingDataMgr>\n";
    }
    {
        std::ofstream f(mods / "patches" / "demo" / "mass.vpatch.json");
        f << R"({"schema":"vise.xml_patch.v1","mod":"demo","target":"common:/data/handling.meta","ops":[{"op":"set_attr","path":"CHandlingDataMgr/HandlingData/Item[handlingName=TESTCAR]/fMass","attr":"value","value":"1500.0"}]})";
    }
    vise_vfs_under_test::VfsIndex index;
    CHECK(index.scan(mods).file_count == 1u);
    std::string live_path;
    CHECK(index.resolve("common:/data/handling.meta", live_path));
    CHECK(live_path.rfind("Z:", 0u) == 0u);
    std::string loose_path;
    CHECK(index.loose_override_path("common:/data/handling.meta", loose_path));
    CHECK(loose_path.rfind("Z:", 0u) != 0u);
    std::ifstream loose_in(loose_path, std::ios::binary);
    CHECK(loose_in.is_open());
    std::string base((std::istreambuf_iterator<char>(loose_in)), std::istreambuf_iterator<char>());
    CHECK(base.find("1000.000000") != std::string::npos);

    vise_vfs_under_test::XmlPatchStore store;
    const auto stats = store.scan(mods);
    CHECK(stats.files_ok == 1u);
    CHECK(stats.targets == 1u);
    const auto published = store.publish_merged(mods, index, "common:/data/handling.meta", base, "loose");
    CHECK(published.status == vise_vfs_under_test::PatchPublishStatus::Published);
    CHECK(published.cache_utf8.rfind("Z:", 0u) != 0u);
    std::ifstream cached_in(published.cache_utf8, std::ios::binary);
    CHECK(cached_in.is_open());
    std::string merged((std::istreambuf_iterator<char>(cached_in)), std::istreambuf_iterator<char>());
    CHECK(merged.find("1500.0") != std::string::npos);
    std::string merged_live_path;
    CHECK(index.resolve("common:/data/handling.meta", merged_live_path));
    CHECK(merged_live_path == std::string("Z:") + published.cache_utf8);
    return true;
}

// Sibling mods' vfs/ roots registered via vise:register_vfs are passed to VfsIndex::scan as extra
// roots: audio:/sfx/*.awc is indexed even when mods/ does not exist yet, reserved folders are
// skipped, and loose mods/ files still take precedence.
bool extra_layer1_root_indexes_audio_and_respects_precedence()
{
    namespace fs = std::filesystem;
    g_host = pengvin_host_api_t{};
    g_host.size = sizeof(g_host);
    g_host.session.to_title_path = &prefixed_title_path;
    const fs::path base = fs::temp_directory_path() / ("vise-vfs-extra-" + std::to_string(getpid()));
    struct Remove {
        const fs::path& dir;
        ~Remove() { std::error_code ec; fs::remove_all(dir, ec); }
    } remove{base};
    const fs::path mods = base / "vise-mods"; // intentionally absent at first
    const fs::path mod_vfs = base / "realistic-guns-sounds" / "vfs";
    const auto add = [&](const fs::path& p, const char* body) {
        fs::create_directories(p.parent_path());
        std::ofstream(p) << body;
    };
    add(mod_vfs / "audio" / "sfx" / "core.resident" / "weapons.awc", "mod-awc");
    add(mod_vfs / "audio" / "sfx" / "core.weapons" / "rifle.awc", "mod-rifle");
    add(mod_vfs / "stream" / "addon" / "a.zdr", "stream");
    add(mod_vfs / "textures" / "a.dgtex", "tex");
    add(mod_vfs / "patches" / "tune.vpatch.json", "{}");
    add(mod_vfs / "README.txt", "readme");

    vise_vfs_under_test::VfsIndex index;
    const auto st1 = index.scan(mods, 65536u, true, {mod_vfs});
    CHECK(st1.root_exists);
    CHECK(st1.file_count == 2u);
    CHECK(st1.mount_count == 1u);
    CHECK(st1.mounts.size() == 1u && st1.mounts[0] == "audio");
    std::string resolved;
    CHECK(index.resolve("audio:/sfx/core.resident/weapons.awc", resolved));
    CHECK(resolved.rfind("Z:", 0u) == 0u);
    CHECK(resolved.find("realistic-guns-sounds") != std::string::npos);

    // Player's loose file in mods/ wins over the registered sibling mod root.
    add(mods / "audio" / "sfx" / "core.resident" / "weapons.awc", "user-awc");
    const auto st2 = index.scan(mods, 65536u, true, {mod_vfs});
    CHECK(st2.file_count == 2u);
    CHECK(st2.skipped_case_collisions == 1u);
    CHECK(index.resolve("audio:/sfx/core.resident/weapons.awc", resolved));
    CHECK(resolved.find("vise-mods") != std::string::npos);
    return true;
}

} // namespace

extern "C" const pengvin_host_api_t* vise_vfs_test_host() noexcept { return &g_host; }
extern "C" const void* vise_vfs_test_menu_extension() noexcept { return nullptr; }

// nullptr when the named case passes, else what failed.
extern "C" const char* vise_vfs_call_hook_test(const char* name)
{
    static std::mutex serial;
    std::lock_guard<std::mutex> lock(serial);
    static thread_local std::string result;
    g_failure.clear();
    const std::string wanted = name;
    bool ok = false;
    if (wanted == "the_call_goes_through_the_detour_and_back")
        ok = the_call_goes_through_the_detour_and_back();
    else if (wanted == "a_refused_install_leaves_the_call_alone")
        ok = a_refused_install_leaves_the_call_alone();
    else if (wanted == "texture_files_are_no_loose_overrides")
        ok = texture_files_are_no_loose_overrides();
    else if (wanted == "xml_patch_maps_title_paths_and_reads_host_loose_base")
        ok = xml_patch_maps_title_paths_and_reads_host_loose_base();
    else if (wanted == "extra_layer1_root_indexes_audio_and_respects_precedence")
        ok = extra_layer1_root_indexes_audio_and_respects_precedence();
    else
        g_failure = "no case " + wanted;
    result = g_failure;
    return ok ? nullptr : result.c_str();
}
