#include "input_keys.hpp"
#include "linux_evdev_input.hpp"

#include <array>
#include <atomic>
#include <cstddef>

#if defined(_WIN32) && !defined(PENGVIN_NATIVE)
#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#ifndef NOMINMAX
#define NOMINMAX
#endif
#include <windows.h>
#endif

namespace vise::luau {

namespace {

std::atomic<bool> g_test_keys_on{false};
std::array<std::atomic<bool>, 256> g_test_keys{};

struct KeyNameEntry {
    std::string_view name;
    int vk;
};

constexpr std::array<KeyNameEntry, 82> kNamedKeys{{
    // Mouse
    {"LMB", 0x01},
    {"MOUSE1", 0x01},
    {"RMB", 0x02},
    {"MOUSE2", 0x02},
    {"MMB", 0x04},
    {"MOUSE3", 0x04},
    {"XBUTTON1", 0x05},
    {"MOUSE4", 0x05},
    {"XBUTTON2", 0x06},
    {"MOUSE5", 0x06},
    // Editing & Navigation
    {"BACKSPACE", 0x08},
    {"BACK", 0x08},
    {"TAB", 0x09},
    {"ENTER", 0x0D},
    {"RETURN", 0x0D},
    {"SHIFT", 0x10},
    {"CTRL", 0x11},
    {"CONTROL", 0x11},
    {"ALT", 0x12},
    {"MENU", 0x12},
    {"PAUSE", 0x13},
    {"CAPSLOCK", 0x14},
    {"CAPS", 0x14},
    {"ESC", 0x1B},
    {"ESCAPE", 0x1B},
    {"SPACE", 0x20},
    {"SPACEBAR", 0x20},
    {"PAGEUP", 0x21},
    {"PGUP", 0x21},
    {"PAGEDOWN", 0x22},
    {"PGDN", 0x22},
    {"END", 0x23},
    {"HOME", 0x24},
    {"LEFT", 0x25},
    {"UP", 0x26},
    {"RIGHT", 0x27},
    {"DOWN", 0x28},
    {"INSERT", 0x2D},
    {"INS", 0x2D},
    {"DELETE", 0x2E},
    {"DEL", 0x2E},
    // Numpad
    {"NUMPAD0", 0x60},
    {"NUMPAD1", 0x61},
    {"NUMPAD2", 0x62},
    {"NUMPAD3", 0x63},
    {"NUMPAD4", 0x64},
    {"NUMPAD5", 0x65},
    {"NUMPAD6", 0x66},
    {"NUMPAD7", 0x67},
    {"NUMPAD8", 0x68},
    {"NUMPAD9", 0x69},
    {"NUM0", 0x60},
    {"NUM1", 0x61},
    {"NUM2", 0x62},
    {"NUM3", 0x63},
    {"NUM4", 0x64},
    {"NUM5", 0x65},
    {"NUM6", 0x66},
    {"NUM7", 0x67},
    {"NUM8", 0x68},
    {"NUM9", 0x69},
    {"MULTIPLY", 0x6A},
    {"ADD", 0x6B},
    {"SUBTRACT", 0x6D},
    {"DECIMAL", 0x6E},
    {"DIVIDE", 0x6F},
    // Left/Right Modifiers
    {"LSHIFT", 0xA0},
    {"RSHIFT", 0xA1},
    {"LCTRL", 0xA2},
    {"LCONTROL", 0xA2},
    {"RCTRL", 0xA3},
    {"RCONTROL", 0xA3},
    {"LALT", 0xA4},
    {"LMENU", 0xA4},
    {"RALT", 0xA5},
    {"RMENU", 0xA5},
    // Punctuation
    {"SEMICOLON", 0xBA},
    {"EQUALS", 0xBB},
    {"PLUS", 0xBB},
    {"COMMA", 0xBC},
    {"MINUS", 0xBD},
    {"PERIOD", 0xBE},
}};

constexpr std::array<KeyNameEntry, 7> kExtraPunctuation{{
    {"SLASH", 0xBF},
    {"GRAVE", 0xC0},
    {"TILDE", 0xC0},
    {"LBRACKET", 0xDB},
    {"BACKSLASH", 0xDC},
    {"RBRACKET", 0xDD},
    {"APOSTROPHE", 0xDE},
}};

char to_upper_ascii(char ch) noexcept
{
    if (ch >= 'a' && ch <= 'z')
        return static_cast<char>(ch - 'a' + 'A');
    return ch;
}

#if defined(_WIN32) && !defined(PENGVIN_NATIVE)
struct User32Api {
    using GetAsyncKeyStateFn = SHORT(WINAPI*)(int);
    using GetForegroundWindowFn = HWND(WINAPI*)();
    using GetWindowThreadProcessIdFn = DWORD(WINAPI*)(HWND, LPDWORD);

    GetAsyncKeyStateFn get_async_key_state = nullptr;
    GetForegroundWindowFn get_foreground_window = nullptr;
    GetWindowThreadProcessIdFn get_window_thread_process_id = nullptr;
};

INIT_ONCE g_user32_once = INIT_ONCE_STATIC_INIT;
User32Api g_user32_api{};
DWORD g_current_pid = 0u;

// Per-tick Windows foreground cache: populated lazily on the first key query
// inside a tick and invalidated at tick boundaries, avoiding repeated
// GetForegroundWindow + GetWindowThreadProcessId calls when multiple keys are
// watched, and doing zero Win32 calls on ticks where no script checks keys.
thread_local bool g_fg_tick_active = false;
thread_local bool g_fg_cache_valid = false;
thread_local bool g_fg_cached_value = false;

BOOL CALLBACK init_user32_api(PINIT_ONCE, PVOID, PVOID*) noexcept
{
    g_current_pid = ::GetCurrentProcessId();
    HMODULE user32 = ::GetModuleHandleW(L"user32.dll");
    if (!user32)
        user32 = ::LoadLibraryExW(L"user32.dll", nullptr, LOAD_LIBRARY_SEARCH_SYSTEM32);
    if (!user32)
        return TRUE;

    g_user32_api.get_async_key_state = reinterpret_cast<User32Api::GetAsyncKeyStateFn>(
        ::GetProcAddress(user32, "GetAsyncKeyState"));
    g_user32_api.get_foreground_window = reinterpret_cast<User32Api::GetForegroundWindowFn>(
        ::GetProcAddress(user32, "GetForegroundWindow"));
    g_user32_api.get_window_thread_process_id =
        reinterpret_cast<User32Api::GetWindowThreadProcessIdFn>(
            ::GetProcAddress(user32, "GetWindowThreadProcessId"));
    return TRUE;
}

bool query_process_foreground_win32() noexcept
{
    if (g_fg_tick_active && g_fg_cache_valid)
        return g_fg_cached_value;
    const HWND fg = g_user32_api.get_foreground_window();
    bool is_fg = false;
    if (fg) {
        DWORD fg_pid = 0;
        g_user32_api.get_window_thread_process_id(fg, &fg_pid);
        is_fg = (fg_pid != 0u && fg_pid == g_current_pid);
    }
    if (g_fg_tick_active) {
        g_fg_cached_value = is_fg;
        g_fg_cache_valid = true;
    }
    return is_fg;
}
#endif

} // namespace

int resolve_virtual_key(std::string_view name) noexcept
{
    if (name.empty() || name.size() > 16u)
        return -1;

    char upper_buf[16]{};
    for (std::size_t i = 0; i < name.size(); ++i)
        upper_buf[i] = to_upper_ascii(name[i]);
    const std::string_view upper(upper_buf, name.size());

    // Single character: A-Z, 0-9, or common symbol literals.
    if (upper.size() == 1u) {
        const char ch = upper[0];
        if (ch >= 'A' && ch <= 'Z')
            return static_cast<int>(ch);
        if (ch >= '0' && ch <= '9')
            return static_cast<int>(ch);
        switch (ch) {
        case '-': return 0xBD;
        case '=': return 0xBB;
        case '[': return 0xDB;
        case ']': return 0xDD;
        case ';': return 0xBA;
        case '\'': return 0xDE;
        case ',': return 0xBC;
        case '.': return 0xBE;
        case '/': return 0xBF;
        case '\\': return 0xDC;
        case '`': return 0xC0;
        default: return -1;
        }
    }

    // Function keys F1..F24.
    if (upper[0] == 'F' && (upper.size() == 2u || upper.size() == 3u)) {
        int num = 0;
        bool valid = true;
        for (std::size_t i = 1u; i < upper.size(); ++i) {
            if (upper[i] < '0' || upper[i] > '9') {
                valid = false;
                break;
            }
            num = num * 10 + (upper[i] - '0');
        }
        if (valid && num >= 1 && num <= 24)
            return 0x6F + num; // VK_F1 = 0x70
    }

    for (const auto& entry : kNamedKeys) {
        if (entry.name == upper)
            return entry.vk;
    }
    for (const auto& entry : kExtraPunctuation) {
        if (entry.name == upper)
            return entry.vk;
    }
    return -1;
}

void reset_test_keys() noexcept
{
    for (auto& key : g_test_keys)
        key.store(false, std::memory_order_relaxed);
    g_test_keys_on.store(true, std::memory_order_release);
}

void set_test_key(int vk, bool down) noexcept
{
    if (vk < 0 || vk > 255)
        return;
    g_test_keys[static_cast<std::size_t>(vk)].store(down, std::memory_order_relaxed);
    g_test_keys_on.store(true, std::memory_order_release);
}

namespace {
constexpr std::size_t kMaxVkOverrides = 8;
std::array<std::atomic<VkOverrideFn>, kMaxVkOverrides> g_vk_overrides{};
std::atomic<HostKeyFn> g_host_key_fn{nullptr};
} // namespace

void register_vk_override(VkOverrideFn fn) noexcept
{
    if (!fn)
        return;
    for (auto& slot : g_vk_overrides) {
        VkOverrideFn cur = slot.load(std::memory_order_acquire);
        if (cur == fn)
            return;
        if (!cur && slot.compare_exchange_strong(cur, fn, std::memory_order_acq_rel))
            return;
    }
}

void clear_vk_overrides() noexcept
{
    for (auto& slot : g_vk_overrides)
        slot.store(nullptr, std::memory_order_release);
}

void set_host_key_fn(HostKeyFn fn) noexcept
{
    g_host_key_fn.store(fn, std::memory_order_release);
}

bool is_virtual_key_down_foreground(int vk) noexcept
{
    if (vk < 0 || vk > 255)
        return false;
    if (g_test_keys_on.load(std::memory_order_acquire))
        return g_test_keys[static_cast<std::size_t>(vk)].load(std::memory_order_relaxed);
    for (const auto& slot : g_vk_overrides) {
        if (const auto fn = slot.load(std::memory_order_acquire)) {
            const int res = fn(vk);
            if (res >= 0)
                return res != 0;
        }
    }
    if (const auto host_fn = g_host_key_fn.load(std::memory_order_acquire))
        return host_fn(vk);
#if defined(_WIN32) && !defined(PENGVIN_NATIVE)
    ::InitOnceExecuteOnce(&g_user32_once, init_user32_api, nullptr, nullptr);
    if (!g_user32_api.get_async_key_state || !g_user32_api.get_foreground_window ||
        !g_user32_api.get_window_thread_process_id) {
        return false;
    }
    if (!query_process_foreground_win32())
        return false;
    return (g_user32_api.get_async_key_state(vk) & 0x8000) != 0;
#elif defined(__linux__)
    return global_linux_evdev_backend().is_vk_down(vk);
#else
    return false;
#endif
}

void poll_input_backend() noexcept
{
#if defined(_WIN32) && !defined(PENGVIN_NATIVE)
    g_fg_tick_active = true;
    g_fg_cache_valid = false;
    g_fg_cached_value = false;
#elif defined(__linux__)
    global_linux_evdev_backend().poll();
#endif
}

void end_input_backend_tick() noexcept
{
#if defined(_WIN32) && !defined(PENGVIN_NATIVE)
    g_fg_tick_active = false;
    g_fg_cache_valid = false;
    g_fg_cached_value = false;
#endif
}

void shutdown_input_backend() noexcept
{
#if defined(_WIN32) && !defined(PENGVIN_NATIVE)
    g_fg_tick_active = false;
    g_fg_cache_valid = false;
    g_fg_cached_value = false;
#elif defined(__linux__)
    global_linux_evdev_backend().shutdown();
#endif
}

} // namespace vise::luau
