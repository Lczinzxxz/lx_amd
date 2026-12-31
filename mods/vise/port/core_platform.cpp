// PengVIn port: the VISE core's function hooks and memory queries.
//
// On a host with ABI 1.6, hooks are links in PengVIn's detour chains (detours.*), which answer why
// they refuse, and memory is asked with regions.query, PengVIn's VirtualQuery: both as upstream does
// on Windows. Older hosts have one detour per function (hooks.install_detour, yes or no) and nothing
// to query memory with; there VISE keeps what it did before: /proc/self/maps, and working out the
// cause of a refusal afterwards.

#include <thread>
#include <chrono>
#include <algorithm>
#include <array>
#include <cstdint>
#include <cstdio>
#include <cstring>
#include <mutex>
#include <span>
#include <unordered_map>

#ifdef _WIN32
#  include <windows.h>
#endif

#include <vise/entry_hook.hpp>

#include "pengvin_host.hpp"
#include "title_code.hpp"

#ifdef _WIN32
#include <windows.h>
#endif

extern "C" const void* pengvin_vise_trampoline_for(const void* site) noexcept;
extern "C" bool pengvin_vise_read_code(const void* site, uint8_t* out, size_t len) noexcept;

namespace {

using vise::core::EntryHook;
using vise::core::EntryHookResult;

// Win32 page protections, as regions.query gives them.
constexpr uint32_t page_noaccess = 0x01u;
constexpr uint32_t page_readonly = 0x02u;
constexpr uint32_t page_readwrite = 0x04u;
constexpr uint32_t page_writecopy = 0x08u;
constexpr uint32_t page_execute_read = 0x20u;
constexpr uint32_t page_execute_readwrite = 0x40u;
constexpr uint32_t page_execute_writecopy = 0x80u;
constexpr uint32_t page_guard = 0x100u;

bool query_region(const pengvin_host_api_t* host, uintptr_t address, pengvin_memory_region_t& out) noexcept
{
    out = {};
    out.size = sizeof(out);
    return host->regions.query(host->regions.ctx, address, &out);
}

// How many bytes at `address` can be read as code, as upstream's code_bytes_at: 0 unless it is
// committed, executable, readable memory. Stops at the end of its region.
std::size_t code_bytes_at(const pengvin_host_api_t* host, const void* address, std::size_t wanted) noexcept
{
    const auto at = reinterpret_cast<uintptr_t>(address);
    pengvin_memory_region_t region{};
    if (address == nullptr || !query_region(host, at, region))
        return 0u;
    if (region.state != PENGVIN_MEM_COMMIT || (region.protect & (page_guard | page_noaccess)) != 0u)
        return 0u;
    const uint32_t protect = region.protect & 0xFFu;
    if (protect != page_execute_read && protect != page_execute_readwrite && protect != page_execute_writecopy)
        return 0u;
    const uintptr_t end = region.base + region.region_size;
    return end > at ? std::min<std::size_t>(wanted, end - at) : 0u;
}

// Older hosts: whether `address` lies in an executable mapping of this process. The title's code is
// mapped into the process, so /proc/self/maps (or VirtualQuery on Windows) covers it as well as the plugins' own libraries.
bool executable_in_maps(const void* address) noexcept
{
#ifdef _WIN32
    MEMORY_BASIC_INFORMATION info{};
    if (!address || ::VirtualQuery(address, &info, sizeof(info)) == 0u)
        return false;
    if (info.State != MEM_COMMIT || (info.Protect & (PAGE_GUARD | PAGE_NOACCESS)) != 0u)
        return false;
    const DWORD p = info.Protect & 0xFFu;
    return p == PAGE_EXECUTE || p == PAGE_EXECUTE_READ || p == PAGE_EXECUTE_READWRITE || p == PAGE_EXECUTE_WRITECOPY;
#else
    const auto wanted = reinterpret_cast<std::uintptr_t>(address);
    std::FILE* const maps = std::fopen("/proc/self/maps", "re");
    if (maps == nullptr)
        return false;
    bool executable = false;
    bool at_line_start = true;
    char line[512];
    while (std::fgets(line, sizeof(line), maps) != nullptr) {
        // A line longer than the buffer (a long library path) comes in pieces: only a line's first piece is parsed.
        const bool starts_line = at_line_start;
        at_line_start = std::strchr(line, '\n') != nullptr;
        unsigned long long start = 0, end = 0;
        char perms[5] = {};
        if (!starts_line || std::sscanf(line, "%llx-%llx %4s", &start, &end, perms) != 3)
            continue;
        if (wanted >= start && wanted < end) {
            executable = perms[2] == 'x';
            break;
        }
    }
    std::fclose(maps);
    return executable;
#endif
}

struct Refusal {
    EntryHookResult result;
    const char* reason;
};

// A detour chain's PENGVIN_HOOK_* answer as upstream's EntryHook gives the same cause.
Refusal chain_refusal(uint32_t code) noexcept
{
    switch (code) {
    case PENGVIN_HOOK_INVALID:
        return {EntryHookResult::bad_address, "the hook target is not the title's code"};
    case PENGVIN_HOOK_BYTES_DIFFER:
        return {EntryHookResult::bytes_differ, "the function does not start with the expected bytes"};
    case PENGVIN_HOOK_UNSUPPORTED:
        return {EntryHookResult::unsupported, "the function's first instructions cannot be moved"};
    case PENGVIN_HOOK_TAKEN:
        return {EntryHookResult::unsupported,
                "another mod holds this function alone, or another hook covers its first bytes"};
    case PENGVIN_HOOK_NO_MEMORY:
        return {EntryHookResult::no_memory, "no free memory within 2 GB of the function"};
    case PENGVIN_HOOK_BUSY:
        return {EntryHookResult::busy, "the jump could not be written right now"};
    default:
        return {EntryHookResult::unsupported, "PengVIn refused the hook"};
    }
}

// Adds a link to the function's detour chain; PENGVIN_HOOK_*. The chain checks 5 to 32 expected
// bytes against the function's own; a shorter expectation is checked here against the same, the
// title's own bytes (title_code.hpp), as upstream checks every expectation.
uint32_t chain_install(const pengvin_host_api_t* host, void* target, std::span<const uint8_t> expected,
                       void* detour, uintptr_t* out_original, uint64_t& out_link) noexcept
{
    if (!expected.empty() && expected.size() < 5u) {
        std::array<uint8_t, 5> now{};
        if (!pengvin_vise_title_code(target, now.data(), expected.size()) ||
            !std::equal(expected.begin(), expected.end(), now.begin()))
            return PENGVIN_HOOK_BYTES_DIFFER;
        expected = {};
    }
    pengvin_detour_desc_t desc{};
    desc.size = sizeof(desc);
    desc.target = reinterpret_cast<uintptr_t>(target);
    desc.expected = expected.empty() ? nullptr : expected.data();
    desc.expected_len = expected.size();
    desc.detour = reinterpret_cast<uintptr_t>(detour);
    desc.out_original = out_original;
    const uint32_t code = host->detours.install(host->detours.ctx, &desc, &out_link);
    if (code != PENGVIN_HOOK_UNSUPPORTED || expected.empty())
        return code;
    // The host takes the expected bytes for the instructions to move, so they have to end where one ends.
    // Windows plugins only name the bytes they know: compare them here, and let the host find the end.
    std::array<uint8_t, EntryHook::max_expected> now{};
    if (expected.size() > now.size() || !pengvin_vise_title_code(target, now.data(), expected.size()) ||
        !std::equal(expected.begin(), expected.end(), now.begin()))
        return code;
    desc.expected = nullptr;
    desc.expected_len = 0u;
    return host->detours.install(host->detours.ctx, &desc, &out_link);
}

// Takes a link out. A link PengVIn no longer knows is gone already.
bool chain_remove(const pengvin_host_api_t* host, uint64_t link) noexcept
{
    const uint32_t code = host->detours.remove(host->detours.ctx, link);
    return code == PENGVIN_HOOK_OK || code == PENGVIN_HOOK_NOT_FOUND;
}

// The chain link of each installed EntryHook (its header has no field for one) and of each of VISE's
// own detours by site.
std::mutex g_links_mutex;
std::unordered_map<const EntryHook*, uint64_t> g_hook_links;
std::unordered_map<uintptr_t, uint64_t> g_site_links;

// Why this thread's last pengvin_vise_install_detour was refused, on a host with detour chains.
thread_local uint32_t t_site_refusal = PENGVIN_HOOK_OK;

// Older hosts: install_detour answers only yes or no. After a no, this works out which of its refusals
// it was, in the order PengVIn checks them, so the plugin gets the same answer Windows VISE gives for
// the same cause.
EntryHookResult refusal_cause(void* site, std::span<const uint8_t> expected, const char** out_reason) noexcept
{
    const auto refuse = [out_reason](EntryHookResult result, const char* reason) noexcept {
        if (out_reason != nullptr)
            *out_reason = reason;
        return result;
    };
    // PengVIn places one detour per function: one already there, from another mod or from VISE itself, keeps it.
    if (pengvin_vise_trampoline_for(site) != nullptr)
        return refuse(EntryHookResult::unsupported,
                      "another hook already sits on this function, and PengVIn allows one per function");
    if (!expected.empty()) {
        std::array<uint8_t, EntryHook::max_expected> found{};
        const std::size_t len = std::min(expected.size(), found.size());
        if (!pengvin_vise_read_code(site, found.data(), len))
            return refuse(EntryHookResult::bad_address, "the hook target could not be read");
        if (expected.size() > found.size() || std::memcmp(found.data(), expected.data(), len) != 0)
            return refuse(EntryHookResult::bytes_differ, "the function does not start with the expected bytes");
    }
    return refuse(EntryHookResult::unsupported,
                  "PengVIn could not place the jump: another hook overlaps the function's first bytes, they cannot "
                  "be moved, or there is no free memory near it");
}

#ifdef _WIN32
// The function of vise_core.dll that leads to `target` (port/companion_entries.S), or `target` without that file.
// Plugins made for Windows ask whether a hook they find is VISE's: whether it leads into vise_core.dll.
void* companion_entry(void* target) noexcept
{
    using Entry = void* (*)(void*);
    const HMODULE core = GetModuleHandleW(L"vise_core.dll");
    const auto entry = core ? reinterpret_cast<Entry>(reinterpret_cast<void*>(GetProcAddress(core, "vise_companion_entry")))
                            : nullptr;
    void* const at = entry ? entry(target) : nullptr;
    return at ? at : target;
}

struct WindowsShape {
    std::array<uint8_t, 16> host{}; // what PengVIn wrote at the site
    std::array<uint8_t, 16> ours{};
};
std::mutex g_shapes_mutex;
std::unordered_map<uintptr_t, WindowsShape> g_shapes; // by site
#endif

} // namespace

extern "C" {

#ifdef _WIN32
// Gives a hook of pengvin_vise_install_detour the bytes VISE's hooks have on Windows: a jump of five bytes, the rest as
// `original`, to a jump into vise_core.dll. From there it goes on to PengVIn's chain, so that other mods' links on
// the same function still run.
bool pengvin_vise_windows_shape(void* site, const uint8_t (&original)[16]) noexcept
{
    const pengvin_host_api_t* const host = PENGVIN_VISE_HOST_WITH(code);
    if (!host || !host->code.near_alloc || !host->code.near_protect || !host->code.patch_paused)
        return false;
    const auto at = reinterpret_cast<uintptr_t>(site);
    WindowsShape shape;
    if (!pengvin_vise_read_code(site, shape.host.data(), shape.host.size()) || shape.host[0] != 0xE9u)
        return false;
    int32_t hop = 0;
    std::memcpy(&hop, shape.host.data() + 1, sizeof(hop));
    void* const chain = reinterpret_cast<void*>(at + 5u + static_cast<intptr_t>(hop));
    void* const entry = companion_entry(chain);
    if (entry == chain)
        return false;
    const uintptr_t stub = host->code.near_alloc(host->code.ctx, 4096u, PAGE_READWRITE);
    if (stub == 0u)
        return false;
    const std::array<uint8_t, 6> jump{0xFFu, 0x25u, 0u, 0u, 0u, 0u};
    std::memcpy(reinterpret_cast<void*>(stub), jump.data(), jump.size());
    std::memcpy(reinterpret_cast<void*>(stub + jump.size()), &entry, sizeof(entry));
    std::memcpy(shape.ours.data(), original, shape.ours.size());
    shape.ours[0] = 0xE9u;
    hop = static_cast<int32_t>(static_cast<intptr_t>(stub) - static_cast<intptr_t>(at + 5u));
    std::memcpy(shape.ours.data() + 1, &hop, sizeof(hop));
    pengvin_code_patch_t patch{};
    patch.size = sizeof(patch);
    patch.len = static_cast<uint32_t>(shape.ours.size());
    patch.addr = at;
    patch.expected = shape.host.data();
    patch.bytes = shape.ours.data();
    if (!host->code.near_protect(host->code.ctx, stub, 4096u, PAGE_EXECUTE_READ) ||
        host->code.patch_paused(host->code.ctx, &patch, 1u, 50u) != PENGVIN_CODE_OK) {
        if (host->code.near_free)
            (void)host->code.near_free(host->code.ctx, stub);
        return false;
    }
    std::scoped_lock lock(g_shapes_mutex);
    g_shapes[at] = shape;
    return true;
}
#endif

bool pengvin_vise_title_code(const void* site, uint8_t* out, size_t len) noexcept
{
    return vise::port::title_code(pengvin_vise_host(), reinterpret_cast<uintptr_t>(site), out, len,
                                  [](uintptr_t at, uint8_t* bytes, std::size_t n) noexcept {
                                      return pengvin_vise_read_code(reinterpret_cast<const void*>(at), bytes, n);
                                  });
}

// One detour on `site` for VISE itself, taken out again by site with pengvin_vise_remove_detour.
bool pengvin_vise_install_detour(void* site, const uint8_t* expected, size_t expected_len, void* detour,
                                 void** out_trampoline) noexcept
{
    const uintptr_t addr = reinterpret_cast<uintptr_t>(site);
#ifdef _WIN32
    detour = companion_entry(detour);
#endif
    uintptr_t tramp = 0;
    uintptr_t* const dest = out_trampoline ? reinterpret_cast<uintptr_t*>(out_trampoline) : &tramp;
    if (const pengvin_host_api_t* host = PENGVIN_VISE_HOST_WITH(detours)) {
        uint64_t link = 0u;
        t_site_refusal = chain_install(host, site, {expected, expected ? expected_len : 0u}, detour, dest, link);
        if (t_site_refusal != PENGVIN_HOOK_OK)
            return false;
        std::scoped_lock lock(g_links_mutex);
        g_site_links[addr] = link;
        return true;
    }
    const pengvin_host_api_t* const host = pengvin_vise_host();
    if (!host || !host->hooks.install_detour)
        return false;
    bool ok = host->hooks.install_detour(host->hooks.ctx, addr, expected, expected_len,
                                         reinterpret_cast<uintptr_t>(detour), dest);
    if (!ok && expected && expected_len >= 5u && host->hooks.trampoline_for && host->memory.read) {
        const uintptr_t existing = host->hooks.trampoline_for(addr);
        uint8_t prefix[5]{};
        if (existing != 0 && host->memory.read(existing, prefix, sizeof(prefix)) &&
            std::memcmp(prefix, expected, sizeof(prefix)) == 0) {
            ok = host->hooks.install_detour(host->hooks.ctx, addr, nullptr, 0u,
                                            reinterpret_cast<uintptr_t>(detour), dest);
        }
    }
    return ok;
}

bool pengvin_vise_remove_detour(void* site) noexcept
{
    const uintptr_t addr = reinterpret_cast<uintptr_t>(site);
#ifdef _WIN32
    if (const pengvin_host_api_t* host = PENGVIN_VISE_HOST_WITH(code)) {
        std::scoped_lock lock(g_shapes_mutex);
        if (const auto shape = g_shapes.find(addr); shape != g_shapes.end()) {
            pengvin_code_patch_t patch{};
            patch.size = sizeof(patch);
            patch.len = static_cast<uint32_t>(shape->second.host.size());
            patch.addr = addr;
            patch.expected = shape->second.ours.data();
            patch.bytes = shape->second.host.data();
            // A plugin's own jump on top of it stays; the host then refuses below, as it did before.
            (void)host->code.patch_paused(host->code.ctx, &patch, 1u, 50u);
            g_shapes.erase(shape);
        }
    }
#endif
    if (const pengvin_host_api_t* host = PENGVIN_VISE_HOST_WITH(detours)) {
        std::scoped_lock lock(g_links_mutex);
        const auto found = g_site_links.find(addr);
        if (found == g_site_links.end() || !chain_remove(host, found->second))
            return false;
        g_site_links.erase(found);
        return true;
    }
    const pengvin_host_api_t* const host = pengvin_vise_host();
    if (!host || !host->hooks.remove_detour)
        return false;
    return host->hooks.remove_detour(host->hooks.ctx, addr);
}

// Why this thread's last pengvin_vise_install_detour was refused, in PengVIn's own words; null on a host
// without detour chains, where only a yes or no is known.
const char* pengvin_vise_last_detour_refusal() noexcept
{
    if (!PENGVIN_VISE_HOST_WITH(detours))
        return nullptr;
    return chain_refusal(t_site_refusal).reason;
}

// readable_allocation_span of game_ui.cpp: how many bytes from `base` (up to `limit`) are readable and
// in one allocation, as upstream asks VirtualQuery.
size_t pengvin_vise_readable_span(uint64_t base, size_t limit) noexcept
{
    if (const pengvin_host_api_t* host = PENGVIN_VISE_HOST_WITH(regions)) {
        uintptr_t allocation = 0u;
        std::size_t size = 0u;
        while (size < limit) {
            const auto at = static_cast<uintptr_t>(base + size);
            pengvin_memory_region_t info{};
            if (!query_region(host, at, info) || info.state != PENGVIN_MEM_COMMIT ||
                (info.protect & (page_guard | page_noaccess)) != 0u ||
                (info.protect & (page_readonly | page_readwrite | page_writecopy | page_execute_read |
                                 page_execute_readwrite | page_execute_writecopy)) == 0u ||
                (allocation != 0u && allocation != info.allocation_base))
                break;
            allocation = info.allocation_base;
            const uintptr_t end = info.base + info.region_size;
            if (end <= at)
                break;
            size += std::min<std::size_t>(limit - size, end - at);
        }
        return size;
    }
    if (base < 0x10000u || limit == 0u)
        return 0u;
#ifdef _WIN32
    void* allocation = nullptr;
    std::size_t total = 0u;
    while (total < limit) {
        const auto at = static_cast<uintptr_t>(base + total);
        MEMORY_BASIC_INFORMATION info{};
        if (::VirtualQuery(reinterpret_cast<const void*>(at), &info, sizeof(info)) == 0u ||
            info.State != MEM_COMMIT || (info.Protect & (PAGE_GUARD | PAGE_NOACCESS)) != 0u ||
            (info.Protect & (PAGE_READONLY | PAGE_READWRITE | PAGE_WRITECOPY | PAGE_EXECUTE_READ |
                             PAGE_EXECUTE_READWRITE | PAGE_EXECUTE_WRITECOPY)) == 0u ||
            (allocation != nullptr && allocation != info.AllocationBase))
            break;
        allocation = info.AllocationBase;
        const uintptr_t end = reinterpret_cast<uintptr_t>(info.BaseAddress) + info.RegionSize;
        if (end <= at)
            break;
        total += std::min<std::size_t>(limit - total, end - at);
    }
    return total;
#else
    std::FILE* f = std::fopen("/proc/self/maps", "re");
    if (!f)
        return 0u;
    char line[512];
    char perms[8];
    unsigned long lo = 0, hi = 0;
    uint64_t cursor = base;
    std::size_t total = 0u;
    while (total < limit && std::fgets(line, sizeof(line), f)) {
        if (std::sscanf(line, "%lx-%lx %7s", &lo, &hi, perms) != 3)
            continue;
        if (hi <= cursor)
            continue;
        if (lo > cursor)
            break;
        if (perms[0] != 'r')
            break;
        const std::size_t avail = static_cast<std::size_t>(hi - cursor);
        const std::size_t take = std::min<std::size_t>(limit - total, avail);
        total += take;
        cursor += take;
    }
    std::fclose(f);
    return total;
#endif
}

// Whether VISE may take this row of the title's pause menu for one of its own: 1 when it is the title's
// (VISE claims it until the page closes) or VISE claimed it already, 0 when it is PengVIn's or another
// mod's, -1 on a host without pause_menu.
int pengvin_vise_pause_row_take(void* row) noexcept
{
    const pengvin_host_api_t* const host = PENGVIN_VISE_HOST_WITH(pause_menu);
    if (!host)
        return -1;
    const auto node = reinterpret_cast<uintptr_t>(row);
    const pengvin_pause_menu_api_t& pause = host->pause_menu;
    switch (pause.row_owner(pause.ctx, node)) {
    case PENGVIN_PAUSE_ROW_THIS:
        return 1;
    case PENGVIN_PAUSE_ROW_TITLE:
        return pause.claim_row(pause.ctx, node) ? 1 : 0;
    default:
        return 0;
    }
}

} // extern "C"

namespace vise::core {

bool EntryHook::supported() noexcept
{
    return true;
}

EntryHookResult EntryHook::install(void* target, void* detour, std::span<const uint8_t> expected,
                                   void** out_original, const char** out_reason) noexcept
{
    const auto refuse = [out_reason](EntryHookResult result, const char* reason) noexcept {
        if (out_reason != nullptr)
            *out_reason = reason;
        return result;
    };
    if (out_reason != nullptr)
        *out_reason = nullptr;
    if (installed())
        return refuse(EntryHookResult::busy, "this hook is already installed");

    if (const pengvin_host_api_t* host = PENGVIN_VISE_HOST_WITH(detours)) {
        // The same checks, in the same order, as upstream's install.
        const std::size_t readable = code_bytes_at(host, target, max_expected);
        if (readable == 0u)
            return refuse(EntryHookResult::bad_address, "the hook target is not executable memory");
        if (target == detour || code_bytes_at(host, detour, 1u) == 0u)
            return refuse(EntryHookResult::bad_address, "the hook detour is not executable memory");
        if (!expected.empty() && expected.size() > readable)
            return refuse(EntryHookResult::bytes_differ, "the function does not start with the expected bytes");
        uintptr_t original = 0u;
        uintptr_t* const dest = out_original ? reinterpret_cast<uintptr_t*>(out_original) : &original;
        // A refused install puts the caller's old value back, as upstream's does.
        const uintptr_t previous = *dest;
        uint64_t link = 0u;
        const uint32_t code = chain_install(host, target, expected, detour, dest, link);
        if (code != PENGVIN_HOOK_OK) {
            *dest = previous;
            const Refusal refusal = chain_refusal(code);
            return refuse(refusal.result, refusal.reason);
        }
        {
            std::scoped_lock lock(g_links_mutex);
            g_hook_links[this] = link;
        }
        target_ = static_cast<uint8_t*>(target);
        trampoline_ = reinterpret_cast<uint8_t*>(*dest);
        return EntryHookResult::ok;
    }

    if (!target || !executable_in_maps(target))
        return refuse(EntryHookResult::bad_address, "the hook target is not executable memory");
    // PengVIn would place a jump to any address, and the game would crash on the first call: refuse it here, as
    // Windows VISE does.
    if (!detour || detour == target || !executable_in_maps(detour))
        return refuse(EntryHookResult::bad_address, "the hook detour is not executable memory");
    void* tramp = nullptr;
    void** const dest = out_original ? out_original : &tramp;
    if (!pengvin_vise_install_detour(target, expected.empty() ? nullptr : expected.data(), expected.size(), detour,
                                     dest))
        return refusal_cause(target, expected, out_reason);
    tramp = *dest;
    target_ = static_cast<uint8_t*>(target);
    trampoline_ = static_cast<uint8_t*>(tramp);
    return EntryHookResult::ok;
}

bool EntryHook::uninstall() noexcept
{
    if (!target_)
        return false;
    if (const pengvin_host_api_t* host = PENGVIN_VISE_HOST_WITH(detours)) {
        std::scoped_lock lock(g_links_mutex);
        const auto found = g_hook_links.find(this);
        if (found == g_hook_links.end() || !chain_remove(host, found->second))
            return false;
        g_hook_links.erase(found);
        target_ = nullptr;
        trampoline_ = nullptr;
        return true;
    }
    // While the jump is still in place the detour still needs its trampoline, so a refusal forgets nothing. PengVIn
    // also refuses when it no longer holds the detour (it took all of VISE's out at once): the jump is gone then, and
    // keeping the hook would block the function for good.
    if (!pengvin_vise_remove_detour(target_) && pengvin_vise_trampoline_for(target_) == trampoline_)
        return false;
    target_ = nullptr;
    trampoline_ = nullptr;
    return true;
}

// New calls skip the detour and go on down the chain, as upstream's disarm sends them to the
// original. Older hosts cannot skip a detour: there disarming is removing.
bool EntryHook::disarm() noexcept
{
    if (!target_)
        return false;
    if (const pengvin_host_api_t* host = PENGVIN_VISE_HOST_WITH(detours)) {
        std::scoped_lock lock(g_links_mutex);
        const auto found = g_hook_links.find(this);
        return found != g_hook_links.end() &&
               host->detours.set_enabled(host->detours.ctx, found->second, false) == PENGVIN_HOOK_OK;
    }
    return uninstall();
}

} // namespace vise::core
