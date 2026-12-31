#include "vfs_platform.hpp"

#include "pengvin_host.hpp"

#include <thread>
#include <chrono>
#include <cstring>
#include <vector>

extern "C" const void* pengvin_vise_menu_extension() noexcept;

namespace vise_vfs::platform {
namespace {

// VirtualQuery's protection bits.
constexpr uint32_t kPageNoAccess = 0x01u;
constexpr uint32_t kPageGuard = 0x100u;

pengvin_utf8_t utf8(const std::string& text) noexcept
{
    return pengvin_utf8_t{reinterpret_cast<const uint8_t*>(text.data()), text.size()};
}

// The title path for `host_path`, or empty when the host has no such call or rejects it.
std::string title_path_of(const std::string& host_path)
{
    const pengvin_host_api_t* h = PENGVIN_VISE_HOST_WITH(session);
    if (h == nullptr || h->session.to_title_path == nullptr || host_path.empty())
        return {};
    std::vector<uint8_t> out(host_path.size() + 16u);
    std::size_t len = h->session.to_title_path(h->session.ctx, utf8(host_path), out.data(), out.size());
    if (len >= out.size()) {
        out.resize(len + 1u);
        len = h->session.to_title_path(h->session.ctx, utf8(host_path), out.data(), out.size());
    }
    if (len == 0u || len >= out.size())
        return {};
    return std::string(reinterpret_cast<const char*>(out.data()), len);
}

} // namespace

std::filesystem::path title_dir()
{
    const pengvin_host_api_t* h = PENGVIN_VISE_HOST_WITH(title_dir);
    if (h == nullptr || h->title_dir.data == nullptr)
        return {};
    return std::filesystem::path(std::u8string_view(
        reinterpret_cast<const char8_t*>(h->title_dir.data), h->title_dir.len));
}

bool live() noexcept
{
    return missing_reason() == nullptr;
}

const char* missing_reason() noexcept
{
    const pengvin_host_api_t* h = pengvin_vise_host();
    if (h == nullptr)
        return "no PengVIn host";
    if (PENGVIN_VISE_HOST_WITH(session) == nullptr || h->session.to_title_path == nullptr)
        return "this PengVIn has no title paths for mods (needs mod ABI 1.6)";
    if (PENGVIN_VISE_HOST_WITH(regions) == nullptr || h->regions.query == nullptr)
        return "this PengVIn has no memory region queries for mods (needs mod ABI 1.6)";
    if (PENGVIN_VISE_HOST_WITH(detours) == nullptr || h->detours.install == nullptr ||
        h->detours.remove == nullptr)
        return "this PengVIn has no detour chains for mods (needs mod ABI 1.6)";
    if (h->memory.read == nullptr || h->memory_ext.run_guarded == nullptr)
        return "this PengVIn has no guarded memory access for mods";
    return nullptr;
}

uintptr_t title_base(uint32_t image_size, uint32_t timestamp) noexcept
{
    const pengvin_host_api_t* h = pengvin_vise_host();
    if (h == nullptr || h->title_base == 0u || h->title_image_size != image_size ||
        h->title_timestamp != timestamp)
        return 0u;
    return h->title_base;
}

RegionAnswer query_region(uintptr_t addr) noexcept
{
    const pengvin_host_api_t* h = PENGVIN_VISE_HOST_WITH(regions);
    if (h == nullptr || h->regions.query == nullptr)
        return {};
    pengvin_memory_region_t region{};
    region.size = sizeof(region);
    if (!h->regions.query(h->regions.ctx, addr, &region))
        return {};
    return {region.state == PENGVIN_MEM_COMMIT && (region.protect & (kPageGuard | kPageNoAccess)) == 0u,
            region.base, region.base + region.region_size};
}

bool read(uintptr_t addr, void* dst, std::size_t len) noexcept
{
    const pengvin_host_api_t* h = pengvin_vise_host();
    return h != nullptr && h->memory.read != nullptr && addr != 0u && dst != nullptr &&
           h->memory.read(addr, static_cast<uint8_t*>(dst), len);
}

bool run_guarded(void (*fn)(uintptr_t), uintptr_t arg) noexcept
{
    const pengvin_host_api_t* h = pengvin_vise_host();
    if (h == nullptr || h->memory_ext.run_guarded == nullptr || fn == nullptr)
        return false;
    uint32_t signal = 0u;
    uintptr_t fault_addr = 0u;
    return h->memory_ext.run_guarded(h->memory_ext.ctx, fn, arg, &signal, &fault_addr) && signal == 0u;
}

uint32_t install_detour(uintptr_t target, const uint8_t* expected, std::size_t expected_len,
                        uintptr_t detour, uintptr_t* out_original, uint64_t* out_handle) noexcept
{
    const pengvin_host_api_t* h = PENGVIN_VISE_HOST_WITH(detours);
    if (h == nullptr || h->detours.install == nullptr || out_handle == nullptr)
        return PENGVIN_HOOK_INVALID;
    pengvin_detour_desc_t desc{};
    desc.size = sizeof(desc);
    desc.flags = 0u;
    desc.target = target;
    desc.expected = expected;
    desc.expected_len = expected_len;
    desc.detour = detour;
    desc.out_original = out_original;
    return h->detours.install(h->detours.ctx, &desc, out_handle);
}

bool remove_detour(uint64_t handle) noexcept
{
    const pengvin_host_api_t* h = PENGVIN_VISE_HOST_WITH(detours);
    return h != nullptr && h->detours.remove != nullptr &&
           h->detours.remove(h->detours.ctx, handle) == PENGVIN_HOOK_OK;
}

const char* detour_status_name(uint32_t status) noexcept
{
    switch (status) {
    case PENGVIN_HOOK_OK:           return "PengVIn detour installed";
    case PENGVIN_HOOK_INVALID:      return "PengVIn refused the detour (not title code)";
    case PENGVIN_HOOK_BYTES_DIFFER: return "PengVIn detour: the function's bytes differ";
    case PENGVIN_HOOK_UNSUPPORTED:  return "PengVIn detour: the first instructions cannot be moved";
    case PENGVIN_HOOK_NO_MEMORY:    return "PengVIn detour: no memory within reach of the function";
    case PENGVIN_HOOK_BUSY:         return "PengVIn detour: the jump could not be written now";
    case PENGVIN_HOOK_TAKEN:        return "PengVIn detour: another hook covers the function's bytes";
    default:                        return "PengVIn detour failed";
    }
}

bool detour_bytes_differ(uint32_t status) noexcept
{
    return status == PENGVIN_HOOK_BYTES_DIFFER || status == PENGVIN_HOOK_TAKEN;
}

bool detour_busy(uint32_t status) noexcept
{
    return status == PENGVIN_HOOK_BUSY;
}

bool swap_slot(void** slot, void* expected, void* replacement) noexcept
{
    const pengvin_host_api_t* h = PENGVIN_VISE_HOST_WITH(code);
    if (h == nullptr || h->code.patch_paused == nullptr || slot == nullptr)
        return false;
    pengvin_code_patch_t patch{};
    patch.size = sizeof(patch);
    patch.len = sizeof(void*);
    patch.addr = reinterpret_cast<uintptr_t>(slot);
    patch.expected = reinterpret_cast<const uint8_t*>(&expected);
    patch.bytes = reinterpret_cast<const uint8_t*>(&replacement);
    return h->code.patch_paused(h->code.ctx, &patch, 1u, 50u) == PENGVIN_CODE_OK;
}

bool CallHook::install(uintptr_t site, uintptr_t detour, const std::array<uint8_t, 5>& expected_call,
                       std::atomic<void*>& out_original) noexcept
{
    const pengvin_host_api_t* h = PENGVIN_VISE_HOST_WITH(code);
    if (h == nullptr || h->code.near_alloc == nullptr || h->code.near_protect == nullptr ||
        h->code.near_free == nullptr || h->code.patch_paused == nullptr || site_ != 0u || detour == 0u ||
        expected_call[0] != 0xE8u)
        return false;
    std::array<uint8_t, 5> live{};
    if (!read(site, live.data(), live.size()) || live != expected_call)
        return false;

    // jmp qword ptr [rip+0]; dq detour
    std::array<uint8_t, 14> stub{0xFFu, 0x25u};
    std::memcpy(stub.data() + 6u, &detour, sizeof(detour));
    if (stub_ == 0u) {
        const uintptr_t block = h->code.near_alloc(h->code.ctx, stub.size(), 0x04u); // PAGE_READWRITE
        if (block == 0u)
            return false;
        std::memcpy(reinterpret_cast<void*>(block), stub.data(), stub.size());
        if (!h->code.near_protect(h->code.ctx, block, stub.size(), 0x20u)) { // PAGE_EXECUTE_READ
            (void)h->code.near_free(h->code.ctx, block);
            return false;
        }
        stub_ = block;
    } else if (std::memcmp(reinterpret_cast<const void*>(stub_), stub.data(), stub.size()) != 0) {
        return false; // made for another detour
    }

    const int64_t next = static_cast<int64_t>(site + 5u);
    const int64_t rel = static_cast<int64_t>(stub_) - next;
    if (rel < INT32_MIN || rel > INT32_MAX)
        return false;
    int32_t old_rel = 0;
    std::memcpy(&old_rel, expected_call.data() + 1u, sizeof(old_rel));
    const int32_t new_rel = static_cast<int32_t>(rel);
    original_ = expected_call;
    patched_[0] = 0xE8u;
    std::memcpy(patched_.data() + 1u, &new_rel, sizeof(new_rel));

    // Before the call can reach the detour.
    out_original.store(reinterpret_cast<void*>(static_cast<uintptr_t>(next + old_rel)),
                       std::memory_order_release);
    pengvin_code_patch_t patch{};
    patch.size = sizeof(patch);
    patch.len = static_cast<uint32_t>(patched_.size());
    patch.addr = site;
    patch.expected = original_.data();
    patch.bytes = patched_.data();
    if (h->code.patch_paused(h->code.ctx, &patch, 1u, 50u) != PENGVIN_CODE_OK)
        return false;
    site_ = site;
    return true;
}

bool CallHook::uninstall() noexcept
{
    if (site_ == 0u)
        return true;
    const pengvin_host_api_t* h = PENGVIN_VISE_HOST_WITH(code);
    if (h == nullptr || h->code.patch_paused == nullptr)
        return false;
    pengvin_code_patch_t patch{};
    patch.size = sizeof(patch);
    patch.len = static_cast<uint32_t>(original_.size());
    patch.addr = site_;
    patch.expected = patched_.data();
    patch.bytes = original_.data();
    if (h->code.patch_paused(h->code.ctx, &patch, 1u, 50u) != PENGVIN_CODE_OK)
        return false;
    site_ = 0u;
    return true;
}

bool to_title_path(std::string& utf8_path)
{
    if (PENGVIN_VISE_HOST_WITH(session) == nullptr)
        return true;
    std::string title = title_path_of(utf8_path);
    if (title.empty())
        return false;
    utf8_path = std::move(title);
    return true;
}

std::size_t title_path_bytes(const std::string& utf8_path)
{
    if (PENGVIN_VISE_HOST_WITH(session) == nullptr)
        return utf8_path.size();
    const std::string title = title_path_of(utf8_path);
    // A path the title cannot open is as unusable as one past the limit.
    return title.empty() ? static_cast<std::size_t>(-1) : title.size();
}

std::filesystem::path plugin_dir()
{
    const pengvin_host_api_t* h = pengvin_vise_host();
    if (h == nullptr)
        return std::filesystem::current_path();
#ifdef _WIN32
    if (h->data_dir.data != nullptr && h->data_dir.len != 0u) {
        return std::filesystem::path(std::string(reinterpret_cast<const char*>(h->data_dir.data), h->data_dir.len)) /
               "plugins";
    }
#endif
    if (h->mod_dir.data == nullptr || h->mod_dir.len == 0u)
        return std::filesystem::current_path();
    return std::filesystem::path(std::string(reinterpret_cast<const char*>(h->mod_dir.data), h->mod_dir.len)) /
           "plugins";
}

std::filesystem::path data_dir()
{
    const pengvin_host_api_t* h = pengvin_vise_host();
    if (h == nullptr || h->data_dir.data == nullptr || h->data_dir.len == 0u)
        return {};
    return std::filesystem::path(std::string(reinterpret_cast<const char*>(h->data_dir.data), h->data_dir.len));
}

const void* menu_extension() noexcept
{
    return pengvin_vise_menu_extension();
}

uint64_t tick_ms() noexcept
{
    return static_cast<uint64_t>(std::chrono::duration_cast<std::chrono::milliseconds>(
                                     std::chrono::steady_clock::now().time_since_epoch())
                                     .count());
}

} // namespace vise_vfs::platform
