// What VISE Menu needs from the system on PengVIn. Each call goes to the PengVIn host API, so the
// menu's Linux branches use these instead of Win32 (GetAsyncKeyState, VirtualQuery, GetModuleHandle...).
#pragma once

#include <cstddef>
#include <cstdint>
#include <filesystem>
#include <type_traits>

struct pengvin_host_api;

namespace vise_menu::platform {

// The PengVIn host VISE was started with, or null before init and after shutdown.
const pengvin_host_api* host() noexcept;

// Keyboard state by Windows virtual-key code, which is PengVIn's key space too. The mouse keys
// (VK_LBUTTON, VK_RBUTTON, VK_MBUTTON, VK_XBUTTON1, VK_XBUTTON2) are the host's mouse buttons
// when it reports them (ABI 1.6), as GetAsyncKeyState answers them on Windows.
bool key_down(int vk) noexcept;

// The PENGVIN_MOUSE_* bit for a mouse virtual key, else 0.
constexpr std::uint32_t mouse_vk_bit(int vk) noexcept
{
    switch (vk) {
    case 0x01: return 1u << 0; // VK_LBUTTON
    case 0x02: return 1u << 1; // VK_RBUTTON
    case 0x04: return 1u << 2; // VK_MBUTTON
    case 0x05: return 1u << 3; // VK_XBUTTON1
    case 0x06: return 1u << 4; // VK_XBUTTON2
    default: return 0u;
    }
}
// Whether the host reports mouse buttons (ABI 1.6 input_more).
bool mouse_buttons_known() noexcept;
// PENGVIN_MOUSE_* held now; 0 without the host call.
std::uint32_t mouse_buttons() noexcept;
// GetCursorPos for the deltas it gives: the sum of every mouse movement PengVIn has reported.
// Only differences between two reads mean anything.
void cursor_pos(long& x, long& y) noexcept;

// Ends the game as PengVIn's pause menu Exit Game does (ABI 1.6 session.request_exit), with
// PengVIn's own deadline. exit_available() is false on hosts without the call.
bool exit_available() noexcept;
bool request_exit() noexcept;

// The library VISE's core is in (libvise.so, holding this menu too), for GetProcAddress as
// GetModuleHandleA("vise_core.dll") gives it on Windows. Null when it cannot be found.
void* core_module() noexcept;

// The folder holding the title's executable (ABI 1.6 title_dir); empty when unknown.
std::filesystem::path title_dir();

// True when the host answers VirtualQuery (ABI 1.6 regions); see vise_menu_win32.hpp.
bool has_virtual_query() noexcept;

// Code near the title (ABI 1.6 code). code_available() is false on hosts without it.
bool code_available() noexcept;
// Zeroed pages within rel32 reach of the whole image; access is PAGE_READWRITE or
// PAGE_EXECUTE_READWRITE. 0 on failure.
std::uintptr_t near_alloc(std::size_t len, std::uint32_t access) noexcept;
bool near_free(std::uintptr_t addr) noexcept;
// Writes len bytes at addr with every other title thread stopped and none inside the site,
// trying up to `attempts` times; `previous` (len bytes) gets what was there. False when the
// host refused or threads kept running inside the site.
bool patch_paused(std::uintptr_t addr, const void* bytes, std::size_t len, void* previous,
                  std::uint32_t attempts) noexcept;
// RtlAddFunctionTable / RtlDeleteFunctionTable for code in this mod's near blocks.
bool add_function_table(const void* functions, std::uint32_t count, std::uint64_t base) noexcept;
bool delete_function_table(const void* functions) noexcept;
// True while the game window has keyboard focus.
bool game_foreground() noexcept;

// The game image as PengVIn mapped it.
std::uintptr_t image_base() noexcept;
std::size_t image_size() noexcept;
std::uint32_t image_timestamp() noexcept;

// Memory access through PengVIn. Unlike a plain memcpy these fail cleanly on unmapped or
// protected addresses, which is what the Windows code gets from VirtualQuery and SEH.
bool readable(std::uintptr_t addr, std::size_t len) noexcept;
bool read(std::uintptr_t addr, void* out, std::size_t len) noexcept;
// Data writes. Code is never patched with this; use the hooks API for code.
bool write(std::uintptr_t addr, const void* data, std::size_t len) noexcept;

// Code patches. `patch_code` swaps `len` bytes at a live code address when they still equal
// `expected` (PengVIn's patch_live); `install_detour` hooks a function's entry and returns the
// trampoline that calls the original. Only one mod may hook a given function.
bool patch_code(std::uintptr_t addr, const void* expected, const void* replacement, std::size_t len) noexcept;
bool install_detour(std::uintptr_t target, const void* expected, std::size_t expected_len,
                    std::uintptr_t detour, std::uintptr_t* trampoline) noexcept;
bool remove_detour(std::uintptr_t target) noexcept;
// Executable memory within reach of a rel32 jump from the game image, holding `code`.
// The stub is read-execute: code in it cannot store into its own page.
std::uintptr_t alloc_near_stub(const void* code, std::size_t len) noexcept;

// Runs fn(arg) and catches a fault in it (SIGSEGV/SIGBUS...), as SEH __try/__except does.
// Returns false if it faulted.
bool run_guarded(void (*fn)(std::uintptr_t), std::uintptr_t arg) noexcept;

// The __try { body } __except { on_fault } shape on top of run_guarded: returns body()'s
// result, or on_fault() when body faulted. Without a PengVIn host body never runs and
// on_fault() is the answer, so a call fails closed instead of running unguarded.
// Like code inside __try, body must not own objects with destructors (a fault skips them).
template <typename R, typename Body, typename OnFault>
R guarded(Body&& body, OnFault&& on_fault) noexcept
{
    struct Frame {
        std::remove_reference_t<Body>* body;
        R result;
    };
    Frame frame{&body, R{}};
    const bool clean = run_guarded(
        [](std::uintptr_t arg) {
            auto& f = *reinterpret_cast<Frame*>(arg);
            f.result = (*f.body)();
        },
        reinterpret_cast<std::uintptr_t>(&frame));
    return clean ? frame.result : on_fault();
}

// The title's TLS block of the title thread this runs on, as the host answers it: gs:[0x58] is
// the title's array on Linux only, on Windows it is WingVIn's own. 0 on any other thread.
std::uintptr_t title_tls_block() noexcept;

// Controller `slot` as PengVIn sees it. Buttons are PENGVIN_PAD_* bits (GameInput order, not
// XInput); `xinput_buttons` converts them for code written against XINPUT_GAMEPAD_*.
struct PadState {
    std::uint32_t buttons = 0u;
    float left_trigger = 0.f, right_trigger = 0.f;
    float left_x = 0.f, left_y = 0.f, right_x = 0.f, right_y = 0.f;
};
bool pad_state(std::uint32_t slot, PadState& out) noexcept;
std::uint16_t xinput_buttons(std::uint32_t pengvin_buttons) noexcept;

// VISE's own data folder (where the Windows build uses %LOCALAPPDATA%\VISE and the exe folder).
std::filesystem::path data_dir();
// The folder VISE was installed into (its mod folder).
std::filesystem::path mod_dir();
// The vise.ini Core read at startup, or where it looks first when there was none (the Windows
// build's game-folder vise.ini).
std::filesystem::path vise_ini_path();

// Milliseconds on a steady clock (GetTickCount64 on Windows).
std::uint64_t tick_ms() noexcept;

// PengVIn action id for "toggle_overlay" (0 if unregistered).
std::uint32_t menu_toggle_action_id() noexcept;

} // namespace vise_menu::platform
