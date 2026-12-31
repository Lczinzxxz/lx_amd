// Checks for tests/native_clothing.rs: the port side of the clothing natives (upstream
// native_items/store/counter.cpp) that runs without the game. Their hooks as links in a fake
// host's detour chains (port/native_clothing_hooks.cpp), and the Windows calls they make
// (port/native_clothing_win32.hpp/.cpp) against real memory and real files.
#include "native_clothing_hooks.hpp"
#include "native_clothing_win32.hpp"
#include "story_flow_code.hpp"
#include "title_code.hpp"

#include <pengvin_mod.h>
#include <vise/code_locator.hpp>

#include <algorithm>
#include <optional>
#include <span>
#include <cerrno>
#include <cstddef>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <filesystem>
#include <mutex>
#include <string>
#include <vector>

#include <unistd.h>

namespace {

using vise::port::native_clothing::HookLinks;

std::string g_failure;

bool fail(const std::string& why)
{
    g_failure = why;
    return false;
}

// A detour chain host that records what it is asked and answers what the case sets.
struct FakeChains {
    uint32_t install_answer = PENGVIN_HOOK_OK;
    uint32_t remove_answer = PENGVIN_HOOK_OK;
    uintptr_t original_to_write = 0u;
    uint64_t next_handle = 100u;
    int installs = 0;
    int removes = 0;
    pengvin_detour_desc_t last_desc{};
    std::vector<uint8_t> last_expected;
    uint64_t last_removed = 0u;
};
FakeChains g_chains;

uint32_t fake_install(uintptr_t ctx, const pengvin_detour_desc_t* desc, uint64_t* out_handle)
{
    auto& c = *reinterpret_cast<FakeChains*>(ctx);
    ++c.installs;
    c.last_desc = *desc;
    c.last_expected.assign(desc->expected, desc->expected + desc->expected_len);
    if (c.install_answer != PENGVIN_HOOK_OK)
        return c.install_answer;
    if (desc->out_original != nullptr)
        *desc->out_original = c.original_to_write;
    *out_handle = c.next_handle++;
    return PENGVIN_HOOK_OK;
}

uint32_t fake_remove(uintptr_t ctx, uint64_t handle)
{
    auto& c = *reinterpret_cast<FakeChains*>(ctx);
    ++c.removes;
    c.last_removed = handle;
    return c.remove_answer;
}

pengvin_detours_api_t fresh_api()
{
    g_chains = FakeChains{};
    pengvin_detours_api_t api{};
    api.ctx = reinterpret_cast<uintptr_t>(&g_chains);
    api.install = &fake_install;
    api.remove = &fake_remove;
    return api;
}

constexpr uint8_t kLookupBytes[16] = {0x56, 0x57, 0x48, 0x83, 0xEC, 0x28, 0x89, 0xD6,
                                      0x48, 0x89, 0xCF, 0xE8, 0x80, 0xFB, 0xE1, 0xFF};

bool hooks_link_once_and_unlink()
{
    const auto api = fresh_api();
    HookLinks links;
    int key = 0;
    uintptr_t original = 0u;
    g_chains.original_to_write = 0x140001234u;
    if (links.install(api, &key, 0x140B1ED80u, kLookupBytes, 0x7000u, &original) != PENGVIN_HOOK_OK)
        return fail("install refused");
    const auto& d = g_chains.last_desc;
    if (d.size != sizeof(pengvin_detour_desc_t) || d.flags != 0u || d.target != 0x140B1ED80u || d.detour != 0x7000u ||
        d.out_original != &original || d.expected_len != sizeof(kLookupBytes) ||
        std::memcmp(g_chains.last_expected.data(), kLookupBytes, sizeof(kLookupBytes)) != 0)
        return fail("the chain was not given the target, the expected bytes, the detour and the original");
    if (original != 0x140001234u)
        return fail("the original was not written through");
    if (!links.installed(&key))
        return fail("not installed after install");
    if (links.install(api, &key, 0x140B1ED80u, kLookupBytes, 0x7000u, &original) != PENGVIN_HOOK_OK ||
        g_chains.installs != 1)
        return fail("a second install of the same hook went to the chain again");
    int other = 0;
    if (links.installed(&other))
        return fail("another key counts as installed");
    if (!links.remove(api, &key) || g_chains.removes != 1 || g_chains.last_removed != 100u)
        return fail("remove did not unlink the installed handle");
    if (links.installed(&key))
        return fail("still installed after remove");
    if (!links.remove(api, &key) || g_chains.removes != 1)
        return fail("removing a hook that is out went to the chain");
    // Installed again after removal: a new link, and the new original.
    g_chains.original_to_write = 0x140005678u;
    if (links.install(api, &key, 0x140B1ED80u, kLookupBytes, 0x7000u, &original) != PENGVIN_HOOK_OK ||
        g_chains.installs != 2 || original != 0x140005678u || !links.installed(&key))
        return fail("reinstall after removal");
    if (!links.remove(api, &key) || g_chains.last_removed != 101u)
        return fail("reinstalled link not the one removed");
    return true;
}

bool hooks_refusals_keep_nothing()
{
    auto api = fresh_api();
    HookLinks links;
    int key = 0;
    uintptr_t original = 0x55u;
    g_chains.install_answer = PENGVIN_HOOK_BYTES_DIFFER;
    if (links.install(api, &key, 0x1000u, kLookupBytes, 0x2000u, &original) != PENGVIN_HOOK_BYTES_DIFFER)
        return fail("the chain's refusal was not passed on");
    if (links.installed(&key))
        return fail("a refused hook counts as installed");
    if (std::strcmp(vise::port::native_clothing::refusal_text(PENGVIN_HOOK_BYTES_DIFFER), "game code does not match") != 0)
        return fail("bytes refusal not worded as upstream's install_hook");
    // Expected bytes outside what a chain checks: refused here, the chain never asked.
    const uint8_t four[4] = {1, 2, 3, 4};
    std::vector<uint8_t> long_bytes(33u, 0x90u);
    g_chains.install_answer = PENGVIN_HOOK_OK;
    if (links.install(api, &key, 0x1000u, four, 0x2000u, &original) != PENGVIN_HOOK_INVALID ||
        links.install(api, &key, 0x1000u, long_bytes, 0x2000u, &original) != PENGVIN_HOOK_INVALID ||
        g_chains.installs != 1)
        return fail("expected bytes under 5 or over 32 reached the chain");
    // A busy removal keeps the link, so the hook can be taken out later.
    if (links.install(api, &key, 0x1000u, kLookupBytes, 0x2000u, &original) != PENGVIN_HOOK_OK)
        return fail("install");
    g_chains.remove_answer = PENGVIN_HOOK_BUSY;
    if (links.remove(api, &key) || !links.installed(&key))
        return fail("a refused removal forgot the link");
    // A link the chain no longer knows is gone already.
    g_chains.remove_answer = PENGVIN_HOOK_NOT_FOUND;
    if (!links.remove(api, &key) || links.installed(&key))
        return fail("a link the chain no longer knows was kept");
    // Every link taken: refused here, not by the chain.
    int keys[HookLinks::capacity + 1u] = {};
    g_chains.installs = 0;
    for (std::size_t i = 0u; i < HookLinks::capacity; ++i) {
        if (links.install(api, &keys[i], 0x1000u + i, kLookupBytes, 0x2000u, &original) != PENGVIN_HOOK_OK)
            return fail("install within capacity refused");
    }
    if (links.install(api, &keys[HookLinks::capacity], 0x9000u, kLookupBytes, 0x2000u, &original) !=
            HookLinks::links_full ||
        g_chains.installs != static_cast<int>(HookLinks::capacity))
        return fail("install past capacity");
    if (std::strcmp(vise::port::native_clothing::refusal_text(HookLinks::links_full), "PengVIn refused the hook") == 0)
        return fail("a full link table is blamed on PengVIn");
    return true;
}

bool utf8_and_wide_round_trip()
{
    using vise::port::native_clothing::utf8_from_wide;
    using vise::port::native_clothing::wide_from_utf8;
    const std::string text = "/home/p\xC3\xA9ngvin/\xE2\x82\xAC/\xF0\x9F\x98\x80.txt"; // é € 😀
    const std::wstring wide = wide_from_utf8(text);
    if (wide != std::wstring(L"/home/p\u00E9ngvin/\u20AC/\U0001F600.txt"))
        return fail("UTF-8 to wide");
    if (utf8_from_wide(wide) != text)
        return fail("wide to UTF-8");
    for (const char* bad : {"\xC0\x80", "\xED\xA0\x80", "\xE2\x82", "\xF4\x90\x80\x80", "\xFF", "a\x80"}) {
        if (!wide_from_utf8(bad).empty())
            return fail(std::string("malformed UTF-8 accepted: ") + bad);
    }
    if (!utf8_from_wide(std::wstring(1u, static_cast<wchar_t>(0xD800))).empty())
        return fail("a lone surrogate was encoded");
    return true;
}

bool committed_pages_are_zeroed_and_writable()
{
    auto* p = static_cast<uint8_t*>(VirtualAlloc(nullptr, 0x68u, MEM_COMMIT | MEM_RESERVE, PAGE_READWRITE));
    if (p == nullptr)
        return fail("VirtualAlloc returned null");
    if ((reinterpret_cast<uintptr_t>(p) & 0xFFFu) != 0u)
        return fail("not page aligned");
    for (std::size_t i = 0u; i < 0x68u; ++i) {
        if (p[i] != 0u)
            return fail("not zeroed");
    }
    std::memset(p, 0xAB, 0x68u);
    if (VirtualAlloc(nullptr, 0x68u, MEM_RESERVE, PAGE_READWRITE) != nullptr ||
        VirtualAlloc(nullptr, 0x68u, MEM_COMMIT | MEM_RESERVE, 0x40u) != nullptr)
        return fail("a use the clothing natives do not make was served");
    return true;
}

bool preload_file_calls_behave_as_windows()
{
    using vise::port::native_clothing::wide_from_utf8;
    std::error_code ec;
    const auto dir = std::filesystem::temp_directory_path(ec) /
                     ("vise-native-clothing-" + std::to_string(static_cast<long>(::getpid())));
    std::filesystem::remove_all(dir, ec);
    if (!std::filesystem::create_directories(dir, ec))
        return fail("no temp dir");
    struct Cleanup {
        std::filesystem::path dir;
        ~Cleanup()
        {
            std::error_code e;
            std::filesystem::remove_all(dir, e);
        }
    } cleanup{dir};
    const std::wstring list = wide_from_utf8((dir / "vise_item_preload.txt").string());
    const std::wstring tmp = list + L".tmp";
    std::FILE* f = nullptr;
    // A list that is not there yet is ENOENT, which upstream reads as empty.
    if (_wfopen_s(&f, list.c_str(), L"rb") != ENOENT || f != nullptr)
        return fail("missing file is not ENOENT");
    for (const char* content : {"1234ABCD 5678EF01\n", "1234ABCD 00000002\n9999AAAA 5678EF01\n"}) {
        if (_wfopen_s(&f, tmp.c_str(), L"wb") != 0 || f == nullptr)
            return fail("cannot write the temporary file");
        const std::size_t n = std::strlen(content);
        if (std::fwrite(content, 1u, n, f) != n || std::fclose(f) != 0)
            return fail("write");
        if (!MoveFileExW(tmp.c_str(), list.c_str(), MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH))
            return fail("replace refused");
        if (std::filesystem::exists(dir / "vise_item_preload.txt.tmp"))
            return fail("the temporary file is still there");
        if (_wfopen_s(&f, list.c_str(), L"rb") != 0 || f == nullptr)
            return fail("cannot read the list back");
        char buf[128] = {};
        const std::size_t got = std::fread(buf, 1u, sizeof(buf) - 1u, f);
        std::fclose(f);
        if (got != n || std::strcmp(buf, content) != 0)
            return fail("the list does not hold what was written last");
    }
    if (MoveFileExW(tmp.c_str(), list.c_str(), MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH))
        return fail("moving a file that is not there succeeded");
    if (MoveFileExW(list.c_str(), tmp.c_str(), MOVEFILE_REPLACE_EXISTING))
        return fail("a move without write-through was served");
    if (!DeleteFileW(list.c_str()) || std::filesystem::exists(dir / "vise_item_preload.txt"))
        return fail("delete");
    if (DeleteFileW(list.c_str()))
        return fail("deleting a missing file succeeded");
    return true;
}

// The title's text lookup as its executable holds it, and as memory holds it with a hook's jump on
// its first bytes (PengVIn's own text hook, or another mod's chain link).
constexpr uint8_t kTextLookupOwn[12] = {0x56, 0x57, 0x53, 0x48, 0x83, 0xEC, 0x40, 0x45, 0x31, 0xC9, 0x31, 0xF6};
constexpr uint8_t kTextLookupHooked[12] = {0xFF, 0x25, 0x00, 0x00, 0x00, 0x00, 0x90, 0x45, 0x31, 0xC9, 0x31, 0xF6};
constexpr uintptr_t kTextLookupAt = 0x14375D280u;

struct FakeTitleBytes {
    bool answers = true;
    int asked = 0;
    uintptr_t last_target = 0u;
    std::size_t last_len = 0u;
};
FakeTitleBytes g_title_bytes;
int g_live_reads = 0;

bool fake_original_bytes(uintptr_t ctx, uintptr_t target, uint8_t* out, size_t len)
{
    auto& t = *reinterpret_cast<FakeTitleBytes*>(ctx);
    ++t.asked;
    t.last_target = target;
    t.last_len = len;
    if (!t.answers || target != kTextLookupAt || len > sizeof(kTextLookupOwn))
        return false;
    std::memcpy(out, kTextLookupOwn, len);
    return true;
}

bool fake_live_read(uintptr_t at, uint8_t* out, std::size_t len) noexcept
{
    ++g_live_reads;
    if (at != kTextLookupAt || len > sizeof(kTextLookupHooked))
        return false;
    std::memcpy(out, kTextLookupHooked, len);
    return true;
}

bool title_code_reads_the_executable_bytes()
{
    using vise::port::title_code;
    g_title_bytes = FakeTitleBytes{};
    g_live_reads = 0;
    pengvin_host_api_t host{};
    host.size = sizeof(host);
    host.detours_more.ctx = reinterpret_cast<uintptr_t>(&g_title_bytes);
    host.detours_more.original_bytes = &fake_original_bytes;
    uint8_t got[12] = {};
    // With the host call: the executable's bytes, though a hook's jump is in memory.
    if (!title_code(&host, kTextLookupAt, got, sizeof(got), &fake_live_read) ||
        std::memcmp(got, kTextLookupOwn, sizeof(got)) != 0)
        return fail("the hooked bytes in memory were read, not the title's own");
    if (g_title_bytes.asked != 1 || g_title_bytes.last_target != kTextLookupAt ||
        g_title_bytes.last_len != sizeof(got) || g_live_reads != 0)
        return fail("the host was not asked for exactly the range, or memory was read too");
    // The host cannot answer (outside the image, no executable): no match, memory is not read instead.
    g_title_bytes.answers = false;
    if (title_code(&host, kTextLookupAt, got, sizeof(got), &fake_live_read) || g_live_reads != 0)
        return fail("a refused range fell back to the bytes in memory");
    // A host table that ends before detours_more, or has no such call: the bytes there now.
    g_title_bytes = FakeTitleBytes{};
    host.size = static_cast<uint32_t>(offsetof(pengvin_host_api_t, detours_more));
    std::memset(got, 0, sizeof(got));
    if (!title_code(&host, kTextLookupAt, got, sizeof(got), &fake_live_read) ||
        std::memcmp(got, kTextLookupHooked, sizeof(got)) != 0 || g_title_bytes.asked != 0 || g_live_reads != 1)
        return fail("an older host's table was read past its end");
    host.size = sizeof(host);
    host.detours_more.original_bytes = nullptr;
    if (!title_code(&host, kTextLookupAt, got, sizeof(got), &fake_live_read) || g_live_reads != 2)
        return fail("a missing original_bytes call was called");
    if (!title_code(nullptr, kTextLookupAt, got, sizeof(got), &fake_live_read) || g_live_reads != 3)
        return fail("no host: memory was not read");
    if (title_code(nullptr, kTextLookupAt, got, sizeof(got), nullptr) ||
        title_code(&host, kTextLookupAt, got, 0u, &fake_live_read) ||
        title_code(&host, kTextLookupAt, nullptr, sizeof(got), &fake_live_read))
        return fail("nothing to read with, or nothing to read, counted as read");
    return true;
}

// Story Flow's code (port/story_flow_code.hpp) in a fake title at kStoryBase: each function as its
// executable holds it, and as memory holds it with PengVIn's script hook jump over the script call's
// first 14 bytes and, so a decode of the wrong bytes shows, other GC check displacements.
constexpr uintptr_t kStoryBase = 0x140000000u;
constexpr uintptr_t kStoryFlag = kStoryBase + 0x09E40E38u;

struct StoryFunction {
    uintptr_t at = 0u;
    std::vector<uint8_t> own;
    std::vector<uint8_t> live;
};
std::vector<StoryFunction> g_story_code;
int g_story_live_reads = 0;
int g_story_own_reads = 0;

void put_rel32(std::vector<uint8_t>& code, std::size_t operand, uintptr_t function, uintptr_t target)
{
    const auto rel = static_cast<int32_t>(static_cast<int64_t>(target) -
                                          static_cast<int64_t>(function + operand + sizeof(int32_t)));
    std::memcpy(code.data() + operand, &rel, sizeof(rel));
}

void build_story_code()
{
    using namespace vise::core::story_flow_layout;
    g_story_code.clear();

    StoryFunction setter{kStoryBase + flag_setter_rva, {}, {}};
    setter.own = {0x38, 0x0D, 0, 0, 0, 0, 0x74, 0x06, 0x88, 0x0D, 0, 0, 0, 0, 0xC3};
    put_rel32(setter.own, 2u, setter.at, kStoryFlag);
    put_rel32(setter.own, 10u, setter.at, kStoryFlag);
    setter.live = setter.own;
    g_story_code.push_back(setter);

    StoryFunction vm{kStoryBase + script_call_rva, {}, {}};
    vm.own = {0x41, 0x57, 0x41, 0x56, 0x41, 0x54, 0x56, 0x57, 0x55, 0x53, 0x48, 0x83, 0xEC, 0x30,
              0x48, 0x8B, 0x41, 0x08, 0x48, 0x89, 0xCE,
              0x65, 0x48, 0x8B, 0x04, 0x25, 0x58, 0x00, 0x00, 0x00,
              0x4C, 0x89, 0xCB, 0x44, 0x89, 0xC5, 0x49, 0x89, 0xD6, 0x44, 0x8B, 0xB8, 0x48, 0x03, 0x00, 0x00};
    vm.live = vm.own;
    const uint8_t jump[14] = {0xFF, 0x25, 0, 0, 0, 0, 0x00, 0x10, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00};
    std::memcpy(vm.live.data(), jump, sizeof(jump));
    g_story_code.push_back(vm);

    StoryFunction allocator{kStoryBase + new_object_rva, {}, {}};
    allocator.own = {0x56, 0x57, 0x53, 0x48, 0x83, 0xEC, 0x30, 0x48, 0x8D, 0x5C, 0x24, 0x28, 0x48,
                     0x89, 0xCE, 0x48, 0x89, 0xD7, 0x48, 0x89, 0xD1, 0x4C, 0x8D, 0x44, 0x24, 0x20};
    allocator.own.resize(gc_check_offset, 0xCC);
    const uint8_t gc[] = {0x48, 0x8B, 0x05, 0, 0, 0, 0, 0x48, 0x89, 0x1E, 0x48, 0x8D, 0x88, 0xFF, 0xFF,
                          0x1F, 0x00, 0x48, 0x39, 0xD8, 0x0F, 0x96, 0xC0, 0x48, 0x39, 0xD9, 0x0F, 0x93,
                          0xC1, 0x20, 0xC1, 0x80, 0xF9, 0x01, 0x75, 0x10, 0x48, 0x2B, 0x35, 0, 0, 0, 0};
    allocator.own.insert(allocator.own.end(), std::begin(gc), std::end(gc));
    put_rel32(allocator.own, gc_check_offset + 3u, allocator.at, kStoryBase + young_heap_rva);
    put_rel32(allocator.own, gc_check_offset + 39u, allocator.at, kStoryBase + old_heap_rva);
    allocator.live = allocator.own;
    put_rel32(allocator.live, gc_check_offset + 3u, allocator.at, kStoryBase + young_heap_rva + 0x1000u);
    put_rel32(allocator.live, gc_check_offset + 39u, allocator.at, kStoryBase + old_heap_rva + 0x1000u);
    g_story_code.push_back(allocator);
}

bool story_bytes(bool own, uintptr_t at, uint8_t* out, std::size_t len)
{
    for (const auto& f : g_story_code) {
        const auto& bytes = own ? f.own : f.live;
        if (at >= f.at && at - f.at <= bytes.size() && len <= bytes.size() - (at - f.at)) {
            std::memcpy(out, bytes.data() + (at - f.at), len);
            return true;
        }
    }
    return false;
}

bool fake_story_original_bytes(uintptr_t ctx, uintptr_t target, uint8_t* out, size_t len)
{
    ++g_story_own_reads;
    return ctx != 0u && story_bytes(true, target, out, len);
}

bool fake_story_live_read(uintptr_t at, uint8_t* out, std::size_t len) noexcept
{
    ++g_story_live_reads;
    return story_bytes(false, at, out, len);
}

bool story_flow_reads_the_titles_own_code()
{
    using vise::core::story_code_globals;
    using namespace vise::core::story_flow_layout;
    build_story_code();
    pengvin_host_api_t host{};
    host.size = sizeof(host);
    host.detours_more.ctx = 1u;
    host.detours_more.original_bytes = &fake_story_original_bytes;
    const auto own_code = [&host](uintptr_t at, uint8_t* out, std::size_t len) noexcept {
        return vise::port::title_code(&host, at, out, len, &fake_story_live_read);
    };
    int readable_asks = 0;
    const auto readable = [&readable_asks](uintptr_t, std::size_t) noexcept {
        ++readable_asks;
        return true;
    };

    // The script hook's jump in memory: matched and decoded from the executable's bytes.
    g_story_live_reads = g_story_own_reads = 0;
    auto found = story_code_globals(kStoryBase, own_code, readable);
    if (found.mission_flag != kStoryFlag)
        return fail("the mission flag did not resolve from the setter's own code");
    if (found.young_heap != kStoryBase + young_heap_rva || found.old_heap != kStoryBase + old_heap_rva)
        return fail("the script heaps did not resolve from the title's own code (the hooked script call or "
                    "the displacements in memory were read)");
    if (g_story_live_reads != 0 || g_story_own_reads != 3 || readable_asks != 3)
        return fail("memory was read, or not exactly the three functions' own code");

    // An older host has only the bytes there now: the hooked script call does not match, so the
    // heaps stay unresolved rather than come from the patch's bytes.
    host.detours_more.original_bytes = nullptr;
    found = story_code_globals(kStoryBase, own_code, readable);
    if (found.mission_flag != kStoryFlag || found.young_heap != 0u || found.old_heap != 0u)
        return fail("memory with the script hook's jump was taken for the script call");

    // Own code that cannot be read resolves nothing, and memory is not read instead.
    host.detours_more.original_bytes = &fake_story_original_bytes;
    host.detours_more.ctx = 0u;
    g_story_live_reads = 0;
    found = story_code_globals(kStoryBase, own_code, readable);
    if (found.mission_flag != 0u || found.young_heap != 0u || found.old_heap != 0u || g_story_live_reads != 0)
        return fail("unreadable own code resolved something, or fell back to memory");
    return true;
}

// The code locator (upstream core/src/code_locator.cpp, PengVIn arm) in a fake image: `live` is
// what memory holds, `own` what the executable holds. pengvin_vise_title_code below answers `own`.
struct LocatorTitle {
    std::vector<std::byte> live;
    std::vector<std::byte> own;
    bool answers = true;
    int asked = 0;
};
LocatorTitle g_locator_title;

bool locator_checks_and_decodes_the_titles_own_code()
{
    using namespace vise::core;
    // An anchor at 0x10 calls the text lookup at 0x40 (rel32 at 0x15); in memory a hook's jump sits
    // on the lookup's first 7 bytes and a patch rewrote the call's displacement to 0x80.
    constexpr uint32_t anchor = 0x10u, lookup = 0x40u, patched_target = 0x80u;
    const uint8_t anchor_code[] = {0x56, 0x57, 0x53, 0x48, 0x83, 0xEC, 0x30, 0x90, 0x90, 0x89, 0xCE, 0x90,
                                   0x90, 0x90, 0x90, 0x90, 0x90, 0x90, 0x90, 0x90, 0xC3};
    auto& t = g_locator_title;
    t = LocatorTitle{};
    t.own.assign(0x100u, std::byte{0xCC});
    std::memcpy(t.own.data() + anchor, anchor_code, sizeof(anchor_code));
    t.own[anchor + 4u] = std::byte{0xE8};
    const auto rel_to = [&](std::vector<std::byte>& image, uint32_t target) {
        const int32_t rel = static_cast<int32_t>(target) - static_cast<int32_t>(anchor + 5u + 4u);
        std::memcpy(image.data() + anchor + 5u, &rel, sizeof(rel));
    };
    rel_to(t.own, lookup);
    std::memcpy(t.own.data() + lookup, kTextLookupOwn, sizeof(kTextLookupOwn));
    t.live = t.own;
    rel_to(t.live, patched_target);
    std::memcpy(t.live.data() + lookup, kTextLookupHooked, sizeof(kTextLookupHooked));
    std::memcpy(t.live.data() + patched_target, kTextLookupOwn, sizeof(kTextLookupOwn));

    const CodeRange code[] = {{0u, 0x100u}};
    const LocatorImage image{std::span<const std::byte>(t.live.data(), t.live.size()), code};
    std::vector<LocatorStep> steps(2);
    steps[0].name = "anchor";
    steps[0].scan = "56 57 53 48 E8 ?? ?? ?? ?? 89 CE";
    steps[1].name = "lookup";
    steps[1].from = "anchor";
    steps[1].rel32 = 5u;
    steps[1].expect = "56 57 53 48 83 EC 40 45 31 C9 31 F6";

    auto located = locate_code(steps, image);
    if (!located.ok)
        return fail("the hooked lookup's own code was refused: " + located.error);
    if (located.rva("lookup") != std::optional<uint32_t>(lookup))
        return fail("the call's displacement was decoded from memory's patched bytes, not the title's own");
    if (t.asked == 0)
        return fail("the title's own code was never asked for");

    // The title's own code differs from the expectation: refused, whatever memory holds.
    steps[1].expect = "56 57 53 48 83 EC 48";
    std::copy(t.own.begin(), t.own.end(), t.live.begin()); // in place: `image` views t.live
    if (locate_code(steps, image).ok)
        return fail("an expectation the title's own code does not meet was accepted");

    // Own code that cannot be read meets no expectation and decodes no displacement.
    steps[1].expect = "56 57 53 48 83 EC 40";
    t.answers = false;
    if (locate_code(steps, image).ok)
        return fail("unreadable own code was taken from memory instead");
    return true;
}

} // namespace

// The port's own-code read (core_platform.cpp), for the code locator under test: the bytes of the
// fake title's executable at the same offset as `site` in its memory.
extern "C" bool pengvin_vise_title_code(const void* site, uint8_t* out, size_t len) noexcept
{
    auto& t = g_locator_title;
    ++t.asked;
    const auto* const at = static_cast<const std::byte*>(site);
    if (!t.answers || t.live.empty() || at < t.live.data() || out == nullptr ||
        static_cast<std::size_t>(at - t.live.data()) > t.live.size() ||
        len > t.live.size() - static_cast<std::size_t>(at - t.live.data()))
        return false;
    std::memcpy(out, t.own.data() + (at - t.live.data()), len);
    return true;
}

// nullptr when the named case passes, else what failed.
extern "C" const char* vise_native_clothing_test(const char* name)
{
    static std::mutex serial;
    std::lock_guard<std::mutex> lock(serial);
    struct Entry {
        const char* name;
        bool (*run)();
    };
    static const Entry kCases[] = {
        {"hooks_link_once_and_unlink", &hooks_link_once_and_unlink},
        {"hooks_refusals_keep_nothing", &hooks_refusals_keep_nothing},
        {"utf8_and_wide_round_trip", &utf8_and_wide_round_trip},
        {"committed_pages_are_zeroed_and_writable", &committed_pages_are_zeroed_and_writable},
        {"preload_file_calls_behave_as_windows", &preload_file_calls_behave_as_windows},
        {"title_code_reads_the_executable_bytes", &title_code_reads_the_executable_bytes},
        {"story_flow_reads_the_titles_own_code", &story_flow_reads_the_titles_own_code},
        {"locator_checks_and_decodes_the_titles_own_code", &locator_checks_and_decodes_the_titles_own_code},
    };
    g_failure.clear();
    for (const auto& c : kCases) {
        if (std::strcmp(c.name, name) == 0)
            return c.run() ? nullptr : g_failure.c_str();
    }
    g_failure = std::string("no case ") + name;
    return g_failure.c_str();
}
