#include "vise_menu_platform.hpp"
#include "vise_menu_win32.hpp"
#include "pengvin_host.hpp"

#include <pengvin_mod.h>

#ifdef _WIN32
#  include <windows.h>
#  include <intrin.h>
#else
#  include <dlfcn.h>
#endif

#include <atomic>
#include <chrono>
#include <string>

extern "C" const pengvin_host_api_t* pengvin_vise_host() noexcept;
// GetAsyncKeyState's mouse keys against PengVIn's button bits.
static_assert(vise_menu::platform::mouse_vk_bit(0x01) == PENGVIN_MOUSE_LEFT);
static_assert(vise_menu::platform::mouse_vk_bit(0x02) == PENGVIN_MOUSE_RIGHT);
static_assert(vise_menu::platform::mouse_vk_bit(0x03) == 0u); // VK_CANCEL is no mouse key
static_assert(vise_menu::platform::mouse_vk_bit(0x04) == PENGVIN_MOUSE_MIDDLE);
static_assert(vise_menu::platform::mouse_vk_bit(0x05) == PENGVIN_MOUSE_X1);
static_assert(vise_menu::platform::mouse_vk_bit(0x06) == PENGVIN_MOUSE_X2);
static_assert(vise_menu::platform::mouse_vk_bit('A') == 0u);
#ifndef _WIN32
static_assert(sizeof(vise_menu::win32::MEMORY_BASIC_INFORMATION) == 48u);
static_assert(vise_menu::win32::MEM_COMMIT == PENGVIN_MEM_COMMIT &&
              vise_menu::win32::MEM_PRIVATE == PENGVIN_MEM_PRIVATE &&
              vise_menu::win32::MEM_MAPPED == PENGVIN_MEM_MAPPED &&
              vise_menu::win32::MEM_IMAGE == PENGVIN_MEM_IMAGE &&
              vise_menu::win32::MEM_FREE == PENGVIN_MEM_FREE);
#endif

// pengvin_vise.cpp: the sum of the mouse movement PengVIn reported.
extern "C" void pengvin_vise_mouse_motion(std::int64_t* x, std::int64_t* y) noexcept;

#ifndef _WIN32
namespace vise_menu::win32 {

SIZE_T VirtualQuery(const void* addr, MEMORY_BASIC_INFORMATION* out, SIZE_T len) noexcept
{
    const auto* h = PENGVIN_VISE_HOST_WITH(regions);
    if (!h || !h->regions.query || !out || len < sizeof(MEMORY_BASIC_INFORMATION))
        return 0u;
    pengvin_memory_region_t region{};
    region.size = sizeof(region);
    if (!h->regions.query(h->regions.ctx, reinterpret_cast<uintptr_t>(addr), &region))
        return 0u;
    *out = MEMORY_BASIC_INFORMATION{};
    out->BaseAddress = reinterpret_cast<void*>(region.base);
    out->AllocationBase = reinterpret_cast<void*>(region.allocation_base);
    out->AllocationProtect = region.allocation_protect;
    out->RegionSize = static_cast<SIZE_T>(region.region_size);
    out->State = region.state;
    out->Protect = region.protect;
    out->Type = region.kind;
    return sizeof(MEMORY_BASIC_INFORMATION);
}

void* GetProcAddress(void* module, const char* name) noexcept
{
    return module && name ? dlsym(module, name) : nullptr;
}

bool GetCursorPos(POINT* out) noexcept
{
    if (!out || !platform::mouse_buttons_known())
        return false;
    long x = 0;
    long y = 0;
    platform::cursor_pos(x, y);
    out->x = static_cast<std::int32_t>(x);
    out->y = static_cast<std::int32_t>(y);
    return true;
}

} // namespace vise_menu::win32
#endif

namespace vise_menu::platform {
namespace {

std::filesystem::path utf8_path(pengvin_utf8_t text)
{
    if (!text.data || text.len == 0u)
        return {};
    return std::filesystem::path(std::string(reinterpret_cast<const char*>(text.data), text.len));
}

} // namespace

const pengvin_host_api* host() noexcept
{
    return pengvin_vise_host();
}

bool key_down(int vk) noexcept
{
    if (const std::uint32_t bit = mouse_vk_bit(vk); bit != 0u && mouse_buttons_known())
        return (mouse_buttons() & bit) != 0u;
    const auto* h = host();
    return h && h->input.is_key_down && vk > 0 && vk < 256 && h->input.is_key_down(static_cast<uint8_t>(vk));
}

bool mouse_buttons_known() noexcept
{
    const auto* h = PENGVIN_VISE_HOST_WITH(input_more);
    return h && h->input_more.mouse_buttons;
}

std::uint32_t mouse_buttons() noexcept
{
    const auto* h = PENGVIN_VISE_HOST_WITH(input_more);
    return h && h->input_more.mouse_buttons ? h->input_more.mouse_buttons(h->input_more.ctx) : 0u;
}

void cursor_pos(long& x, long& y) noexcept
{
    std::int64_t sx = 0;
    std::int64_t sy = 0;
    pengvin_vise_mouse_motion(&sx, &sy);
    x = static_cast<long>(sx);
    y = static_cast<long>(sy);
}

bool exit_available() noexcept
{
    const auto* h = PENGVIN_VISE_HOST_WITH(session);
    return h && h->session.request_exit;
}

bool request_exit() noexcept
{
    const auto* h = PENGVIN_VISE_HOST_WITH(session);
    return h && h->session.request_exit && h->session.request_exit(h->session.ctx);
}

void* core_module() noexcept
{
#ifdef _WIN32
    static void* const handle = []() noexcept -> void* {
        HMODULE mod = nullptr;
        if (::GetModuleHandleExW(
                GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
                reinterpret_cast<LPCWSTR>(&core_module), &mod))
            return static_cast<void*>(mod);
        return nullptr;
    }();
    return handle;
#else
    // The handle of the library holding this function; the loader already has it, so
    // RTLD_NOLOAD only looks it up. One reference is kept, as GetModuleHandle does not add one
    // and the library stays loaded while the menu runs.
    static void* const handle = []() noexcept -> void* {
        Dl_info info{};
        if (dladdr(reinterpret_cast<const void*>(&core_module), &info) == 0 || !info.dli_fname)
            return nullptr;
        return dlopen(info.dli_fname, RTLD_NOW | RTLD_NOLOAD);
    }();
    return handle;
#endif
}

std::filesystem::path title_dir()
{
    const auto* h = PENGVIN_VISE_HOST_WITH(title_dir);
    return h ? utf8_path(h->title_dir) : std::filesystem::path{};
}

bool has_virtual_query() noexcept
{
    const auto* h = PENGVIN_VISE_HOST_WITH(regions);
    return h && h->regions.query;
}

bool code_available() noexcept
{
    const auto* h = PENGVIN_VISE_HOST_WITH(code);
    return h && h->code.near_alloc && h->code.near_free && h->code.patch_paused &&
           h->code.add_function_table && h->code.delete_function_table;
}

std::uintptr_t near_alloc(std::size_t len, std::uint32_t access) noexcept
{
    const auto* h = PENGVIN_VISE_HOST_WITH(code);
    return h && h->code.near_alloc ? h->code.near_alloc(h->code.ctx, len, access) : 0u;
}

bool near_free(std::uintptr_t addr) noexcept
{
    const auto* h = PENGVIN_VISE_HOST_WITH(code);
    return h && h->code.near_free && addr != 0u && h->code.near_free(h->code.ctx, addr);
}

bool patch_paused(std::uintptr_t addr, const void* bytes, std::size_t len, void* previous,
                  std::uint32_t attempts) noexcept
{
    const auto* h = PENGVIN_VISE_HOST_WITH(code);
    if (!h || !h->code.patch_paused || addr == 0u || !bytes || len == 0u || len > PENGVIN_CODE_PATCH_MAX)
        return false;
    pengvin_code_patch_t patch{};
    patch.size = sizeof(patch);
    patch.len = static_cast<uint32_t>(len);
    patch.addr = addr;
    patch.bytes = static_cast<const uint8_t*>(bytes);
    patch.out_previous = static_cast<uint8_t*>(previous);
    return h->code.patch_paused(h->code.ctx, &patch, 1u, attempts) == PENGVIN_CODE_OK;
}

bool add_function_table(const void* functions, std::uint32_t count, std::uint64_t base) noexcept
{
    const auto* h = PENGVIN_VISE_HOST_WITH(code);
    return h && h->code.add_function_table && functions &&
           h->code.add_function_table(h->code.ctx, functions, count, base);
}

bool delete_function_table(const void* functions) noexcept
{
    const auto* h = PENGVIN_VISE_HOST_WITH(code);
    return h && h->code.delete_function_table && functions &&
           h->code.delete_function_table(h->code.ctx, functions);
}

bool game_foreground() noexcept
{
    const auto* h = host();
    return h && h->input.window_focused && h->input.window_focused();
}

std::uintptr_t image_base() noexcept
{
    const auto* h = host();
    return h ? h->title_base : 0u;
}

std::size_t image_size() noexcept
{
    const auto* h = host();
    return h ? h->title_image_size : 0u;
}

std::uint32_t image_timestamp() noexcept
{
    const auto* h = host();
    return h ? h->title_timestamp : 0u;
}

bool readable(std::uintptr_t addr, std::size_t len) noexcept
{
    const auto* h = host();
    return h && h->memory.is_readable && addr != 0u && h->memory.is_readable(addr, len);
}

bool read(std::uintptr_t addr, void* out, std::size_t len) noexcept
{
    const auto* h = host();
    return h && h->memory.read && addr != 0u && out &&
           h->memory.read(addr, static_cast<uint8_t*>(out), len);
}

bool write(std::uintptr_t addr, const void* data, std::size_t len) noexcept
{
    const auto* h = host();
    return h && h->memory.write && addr != 0u && data &&
           h->memory.write(addr, static_cast<const uint8_t*>(data), len);
}

bool patch_code(std::uintptr_t addr, const void* expected, const void* replacement, std::size_t len) noexcept
{
    const auto* h = host();
    return h && h->memory_ext.patch_live && addr != 0u && expected && replacement && len != 0u &&
           h->memory_ext.patch_live(h->memory_ext.ctx, addr, static_cast<const uint8_t*>(expected),
                                    static_cast<const uint8_t*>(replacement), len);
}

bool install_detour(std::uintptr_t target, const void* expected, std::size_t expected_len,
                    std::uintptr_t detour, std::uintptr_t* trampoline) noexcept
{
    const auto* h = host();
    return h && h->hooks.install_detour && target != 0u && detour != 0u &&
           h->hooks.install_detour(h->hooks.ctx, target, static_cast<const uint8_t*>(expected), expected_len,
                                   detour, trampoline);
}

bool remove_detour(std::uintptr_t target) noexcept
{
    const auto* h = host();
    return h && h->hooks.remove_detour && h->hooks.remove_detour(h->hooks.ctx, target);
}

std::uintptr_t alloc_near_stub(const void* code, std::size_t len) noexcept
{
    const auto* h = host();
    return h && h->hooks.alloc_near_stub && code && len != 0u
               ? h->hooks.alloc_near_stub(static_cast<const uint8_t*>(code), len)
               : 0u;
}

bool run_guarded(void (*fn)(std::uintptr_t), std::uintptr_t arg) noexcept
{
    const auto* h = host();
    if (!h || !h->memory_ext.run_guarded || !fn)
        return false;
    uint32_t signal = 0u;
    uintptr_t fault_addr = 0u;
    return h->memory_ext.run_guarded(h->memory_ext.ctx, fn, arg, &signal, &fault_addr) && signal == 0u;
}

std::uintptr_t title_tls_block() noexcept
{
    const auto* h = host();
    if (!h || !h->memory.title_tls_block)
        return 0u;
#ifdef _WIN32
    return static_cast<std::uintptr_t>(__readgsqword(0x58));
#else
    std::uintptr_t array = 0u;
    asm volatile("mov %%gs:0x58, %0" : "=r"(array));
    return array;
#endif
}

bool pad_state(std::uint32_t slot, PadState& out) noexcept
{
    const auto* h = host();
    pengvin_pad_t pad{};
    if (!h || !h->input.pad_state || !h->input.pad_state(slot, &pad))
        return false;
    out.buttons = pad.buttons;
    out.left_trigger = pad.left_trigger;
    out.right_trigger = pad.right_trigger;
    out.left_x = pad.left_x;
    out.left_y = pad.left_y;
    out.right_x = pad.right_x;
    out.right_y = pad.right_y;
    return true;
}

std::uint16_t xinput_buttons(std::uint32_t b) noexcept
{
    // XINPUT_GAMEPAD_* values.
    struct Map { std::uint32_t pengvin; std::uint16_t xinput; };
    static constexpr Map kMap[] = {
        {PENGVIN_PAD_DPAD_UP, 0x0001u},        {PENGVIN_PAD_DPAD_DOWN, 0x0002u},
        {PENGVIN_PAD_DPAD_LEFT, 0x0004u},      {PENGVIN_PAD_DPAD_RIGHT, 0x0008u},
        {PENGVIN_PAD_MENU, 0x0010u},           {PENGVIN_PAD_VIEW, 0x0020u},
        {PENGVIN_PAD_LEFT_THUMB, 0x0040u},     {PENGVIN_PAD_RIGHT_THUMB, 0x0080u},
        {PENGVIN_PAD_LEFT_SHOULDER, 0x0100u},  {PENGVIN_PAD_RIGHT_SHOULDER, 0x0200u},
        {PENGVIN_PAD_A, 0x1000u},              {PENGVIN_PAD_B, 0x2000u},
        {PENGVIN_PAD_X, 0x4000u},              {PENGVIN_PAD_Y, 0x8000u},
    };
    std::uint16_t out = 0u;
    for (const auto& m : kMap)
        if (b & m.pengvin)
            out = static_cast<std::uint16_t>(out | m.xinput);
    return out;
}

std::filesystem::path data_dir()
{
    const auto* h = host();
    return h ? utf8_path(h->data_dir) : std::filesystem::path{};
}

extern "C" const char* pengvin_vise_ini_path() noexcept; // pengvin_vise.cpp

std::filesystem::path vise_ini_path()
{
    const char* path = pengvin_vise_ini_path();
    return path && *path ? std::filesystem::path(path) : std::filesystem::path{};
}

std::filesystem::path mod_dir()
{
    const auto* h = host();
    return h ? utf8_path(h->mod_dir) : std::filesystem::path{};
}

std::uint64_t tick_ms() noexcept
{
    return static_cast<std::uint64_t>(std::chrono::duration_cast<std::chrono::milliseconds>(
        std::chrono::steady_clock::now().time_since_epoch()).count());
}

namespace {
std::atomic<std::uint32_t> g_menu_toggle_action_id{0u};
}

std::uint32_t menu_toggle_action_id() noexcept
{
    return g_menu_toggle_action_id.load(std::memory_order_acquire);
}

} // namespace vise_menu::platform

extern "C" void pengvin_vise_set_menu_toggle_action_id(std::uint32_t id) noexcept
{
    vise_menu::platform::g_menu_toggle_action_id.store(id, std::memory_order_release);
}
