// What vise-vfs needs from the system on PengVIn. Each call goes to the PengVIn host API, so the
// plugin's Linux branches use these instead of Win32 (VirtualQuery, ReadProcessMemory, SEH, the
// code patcher in core/src/hook_memory.cpp, GetModuleFileName...). The live hooks need ABI 1.6
// (regions, detour chains, title paths); on an older host `live()` is false and they stay off.
#pragma once

#include "readable_regions.hpp"

#include <array>
#include <atomic>
#include <cstddef>
#include <cstdint>
#include <filesystem>
#include <mutex>
#include <shared_mutex>
#include <string>
#include <type_traits>

#include <pengvin_mod.h>
#include <vise/game_call.hpp>

namespace vise_vfs::platform {

// True when the host has every call the live fiDevice and RawStreamer hooks use.
bool live() noexcept;
// Why live() is false, for the hook's status line.
const char* missing_reason() noexcept;

// The title image's base when PengVIn mapped the build with this size and timestamp, else 0.
uintptr_t title_base(uint32_t image_size, uint32_t timestamp) noexcept;

// VirtualQuery for `addr` (regions.query): readable when committed without guard or no-access.
RegionAnswer query_region(uintptr_t addr) noexcept;

// Copies `len` bytes at `addr`; false when any of them cannot be read.
bool read(uintptr_t addr, void* dst, std::size_t len) noexcept;

// Runs fn(arg) and catches a fault in it (SIGSEGV/SIGBUS...), as SEH __try/__except does.
// Returns false if it faulted or no host can guard it.
bool run_guarded(void (*fn)(uintptr_t), uintptr_t arg) noexcept;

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
        [](uintptr_t arg) {
            auto& f = *reinterpret_cast<Frame*>(arg);
            f.result = (*f.body)();
        },
        reinterpret_cast<uintptr_t>(&frame));
    return clean ? frame.result : on_fault();
}

// A detour on `target` in PengVIn's detour chain, after the function's first `expected_len`
// bytes are checked against `expected`. `*out_original` (8-aligned) is set before the detour
// goes live and stays callable for the life of the process. Returns PENGVIN_HOOK_*.
uint32_t install_detour(uintptr_t target, const uint8_t* expected, std::size_t expected_len,
                        uintptr_t detour, uintptr_t* out_original, uint64_t* out_handle) noexcept;
// Unlinks a detour from install_detour. The function's bytes come back with the chain's last link.
bool remove_detour(uint64_t handle) noexcept;
// PENGVIN_HOOK_* as text.
const char* detour_status_name(uint32_t status) noexcept;
// install_detour's status says the function's bytes are not the expected ones, or a hook that
// cannot share them holds them (what Windows sees as a changed prologue).
bool detour_bytes_differ(uint32_t status) noexcept;
// install_detour's status says the jump could not be written now; a later try may work.
bool detour_busy(uint32_t status) noexcept;

// Writes `replacement` in a function table entry of the title when it still holds `expected`, with
// the other title threads stopped (code.patch_paused). False when it holds something else.
bool swap_slot(void** slot, void* expected, void* replacement) noexcept;

// Upstream's vise::core::CallHook (core/src/call_hook.cpp): one `E8 rel32` call of the title sent to
// a detour through a jump stub near the title. The host's code.patch_paused writes the call with every
// other title thread stopped. The stub and `out_original` stay for the life of the process, for a call
// already on its way.
class CallHook {
public:
    bool install(uintptr_t site, uintptr_t detour, const std::array<uint8_t, 5>& expected_call,
                 std::atomic<void*>& out_original) noexcept;
    // True once the title's own call is back (or none was replaced).
    bool uninstall() noexcept;
    bool installed() const noexcept { return site_ != 0u; }

private:
    uintptr_t site_ = 0u;
    uintptr_t stub_ = 0u; // kept for the next install
    std::array<uint8_t, 5> original_{};
    std::array<uint8_t, 5> patched_{};
};

// A host path turned into the path the title opens that file by (G:\... inside the title's
// folder, else Z:\...), in place. False when the host rejects the path. Unchanged on a host
// without the call, which also has no live hooks to hand the path to.
bool to_title_path(std::string& utf8_path);
// The byte length of utf8_path's title path, as the Windows build measures its own path.
std::size_t title_path_bytes(const std::string& utf8_path);

// Where vise-vfs would sit on Windows: <VISE mod folder>/plugins, so its base folder (the
// game folder on Windows) is VISE's mod folder. The working directory when there is none.
std::filesystem::path plugin_dir();

// The game folder (ABI 1.6 title_dir); empty when the host gives none.
std::filesystem::path title_dir();

// VISE's persistent data folder (.pengvin/data/vise), so unified packages/ stays aligned with
// Luau and survives VISE updates. Empty when the host gave none.
std::filesystem::path data_dir();

// VISE Menu's extension table (vise_menu_get_ext_v1), built into libvise like vise-vfs.
const void* menu_extension() noexcept;

// Milliseconds on a steady clock (GetTickCount64 on Windows).
uint64_t tick_ms() noexcept;

} // namespace vise_vfs::platform

#ifdef _WIN32
#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#ifndef NOMINMAX
#define NOMINMAX
#endif
#include <windows.h>
#else
// The Win32 slim reader/writer lock the hooks admit their callers with.
using SRWLOCK = std::shared_mutex;
#define SRWLOCK_INIT {}
inline void AcquireSRWLockShared(SRWLOCK* lock) { lock->lock_shared(); }
inline void ReleaseSRWLockShared(SRWLOCK* lock) { lock->unlock_shared(); }
inline void AcquireSRWLockExclusive(SRWLOCK* lock) { lock->lock(); }
inline void ReleaseSRWLockExclusive(SRWLOCK* lock) { lock->unlock(); }
using DWORD = uint32_t;
#endif
