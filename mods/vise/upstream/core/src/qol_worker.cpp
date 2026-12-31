#include <vise/qol_worker.hpp>

#ifdef _WIN32

#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#ifndef NOMINMAX
#define NOMINMAX
#endif
#include <windows.h>

#include <algorithm>
#include <array>
#include <chrono>
#include <cmath>
#include <cstdint>
#include <cstdio>
#include <cstring>
#include <vector>

namespace vise::core {
namespace {

// ---- Game window finder -----------------------------------------------------

struct FindWin {
    DWORD pid = 0;
    DWORD self_tid = 0;
    HWND best = nullptr;
    int64_t area = 0;
};

BOOL CALLBACK enum_game_windows(HWND hwnd, LPARAM lparam)
{
    auto* const f = reinterpret_cast<FindWin*>(lparam);
    DWORD pid = 0;
    const DWORD tid = GetWindowThreadProcessId(hwnd, &pid);
    if (pid != f->pid || tid == f->self_tid || !IsWindowVisible(hwnd))
        return TRUE;
    RECT rc{};
    if (!GetClientRect(hwnd, &rc))
        return TRUE;
    const int64_t area = static_cast<int64_t>(rc.right - rc.left) * static_cast<int64_t>(rc.bottom - rc.top);
    if (area > f->area) {
        f->best = hwnd;
        f->area = area;
    }
    return TRUE;
}

HWND find_game_window() noexcept
{
    FindWin f{};
    f.pid = GetCurrentProcessId();
    f.self_tid = GetCurrentThreadId();
    EnumWindows(&enum_game_windows, reinterpret_cast<LPARAM>(&f));
    return f.best;
}

// ---- Multi-controller activity reader (XInput + SDL3 + WinMM HID) -----------

struct XInputGamepad {
    uint16_t buttons;
    uint8_t left_trigger;
    uint8_t right_trigger;
    int16_t thumb_lx;
    int16_t thumb_ly;
    int16_t thumb_rx;
    int16_t thumb_ry;
};
struct XInputState {
    uint32_t packet_number;
    XInputGamepad gamepad;
};
using XInputGetStateFn = DWORD(WINAPI*)(DWORD, XInputState*);

struct JoyInfoEx {
    DWORD dwSize;
    DWORD dwFlags;
    DWORD dwXpos;
    DWORD dwYpos;
    DWORD dwZpos;
    DWORD dwRpos;
    DWORD dwUpos;
    DWORD dwVpos;
    DWORD dwButtons;
    DWORD dwButtonNumber;
    DWORD dwPOV;
    DWORD dwReserved1;
    DWORD dwReserved2;
};
using JoyGetPosExFn = UINT(WINAPI*)(UINT, JoyInfoEx*);
constexpr DWORD kJoyReturnAll = 0xFFu;

using SdlGetGamepadsFn = uint32_t* (*)(int* count);
using SdlGetGamepadFromIdFn = void* (*)(uint32_t instance_id);
using SdlGetGamepadButtonFn = bool (*)(void* gamepad, int button);
using SdlGetGamepadAxisFn = int16_t (*)(void* gamepad, int axis);
using SdlFreeFn = void (*)(void* mem);

class PadReader {
public:
    void load() noexcept
    {
        constexpr const wchar_t* kXInputDlls[] = {
            L"C:\\Windows\\System32\\xinput1_4.dll",
            L"C:\\Windows\\System32\\xinput1_3.dll",
            L"C:\\Windows\\System32\\xinput9_1_0.dll",
        };
        for (const wchar_t* dll : kXInputDlls) {
            if (HMODULE h = LoadLibraryW(dll)) {
                if (auto p = reinterpret_cast<XInputGetStateFn>(GetProcAddress(h, "XInputGetState"))) {
                    xinput_ = p;
                    break;
                }
            }
        }
        if (HMODULE h = LoadLibraryW(L"C:\\Windows\\System32\\winmm.dll")) {
            joy_ = reinterpret_cast<JoyGetPosExFn>(GetProcAddress(h, "joyGetPosEx"));
        }
        try_bind_sdl3();
    }

    uint64_t signature() noexcept
    {
        if (!sdl_get_gamepads_)
            try_bind_sdl3();

        uint64_t h = 0xcbf29ce484222325ull;
        auto mix = [&](uint64_t v) {
            h ^= v;
            h *= 0x100000001b3ull;
        };

        // 1. XInput (Xbox One / Series / 360 / XInput wrappers)
        if (xinput_) {
            for (DWORD user = 0; user < 4u; ++user) {
                XInputState st{};
                if (xinput_(user, &st) == 0u) {
                    const auto& g = st.gamepad;
                    const int16_t lx = std::abs(g.thumb_lx) > 7500 ? static_cast<int16_t>(g.thumb_lx >> 10) : 0;
                    const int16_t ly = std::abs(g.thumb_ly) > 7500 ? static_cast<int16_t>(g.thumb_ly >> 10) : 0;
                    const int16_t rx = std::abs(g.thumb_rx) > 7500 ? static_cast<int16_t>(g.thumb_rx >> 10) : 0;
                    const int16_t ry = std::abs(g.thumb_ry) > 7500 ? static_cast<int16_t>(g.thumb_ry >> 10) : 0;
                    const uint8_t lt = g.left_trigger > 40 ? static_cast<uint8_t>(g.left_trigger >> 4) : 0;
                    const uint8_t rt = g.right_trigger > 40 ? static_cast<uint8_t>(g.right_trigger >> 4) : 0;
                    mix((static_cast<uint64_t>(user) << 48) | g.buttons);
                    mix((static_cast<uint64_t>(static_cast<uint16_t>(lx)) << 48) |
                        (static_cast<uint64_t>(static_cast<uint16_t>(ly)) << 32) |
                        (static_cast<uint64_t>(static_cast<uint16_t>(rx)) << 16) |
                        static_cast<uint64_t>(static_cast<uint16_t>(ry)));
                    mix((static_cast<uint64_t>(lt) << 8) | rt);
                }
            }
        }

        // 2. SDL3 (DualSense, DualShock 4, Switch Pro, Steam Deck, Steam Controller, 8BitDo, etc.)
        if (sdl_get_gamepads_ && sdl_from_id_ && sdl_btn_ && sdl_axis_ && sdl_free_) {
            int count = 0;
            uint32_t* ids = sdl_get_gamepads_(&count);
            if (ids) {
                const int n = std::min(count, 4);
                for (int i = 0; i < n; ++i) {
                    void* pad = sdl_from_id_(ids[i]);
                    if (!pad)
                        continue;
                    uint32_t btns = 0;
                    for (int b = 0; b < 21; ++b) {
                        if (sdl_btn_(pad, b))
                            btns |= (1u << b);
                    }
                    mix(0x53444C3300000000ull | (static_cast<uint64_t>(ids[i]) << 24) | btns);
                    uint64_t axes = 0;
                    for (int a = 0; a < 6; ++a) {
                        const int16_t raw = sdl_axis_(pad, a);
                        const int threshold = (a >= 4) ? 5000 : 7500;
                        const int16_t q = std::abs(raw) > threshold ? static_cast<int16_t>(raw >> 11) : 0;
                        axes = (axes << 10) ^ static_cast<uint64_t>(static_cast<uint16_t>(q));
                    }
                    mix(axes);
                }
                sdl_free_(ids);
            }
        }

        // 3. WinMM HID fallback (DirectInput / generic USB gamepads)
        if (joy_) {
            for (UINT id = 0; id < 8u; ++id) {
                JoyInfoEx ji{};
                ji.dwSize = sizeof(ji);
                ji.dwFlags = kJoyReturnAll;
                if (joy_(id, &ji) == 0u) {
                    auto axis = [](DWORD v) -> uint32_t {
                        const int64_t d = std::abs(static_cast<int64_t>(v) - 32768);
                        return d > 9000 ? (v >> 12) : 8u;
                    };
                    const uint32_t pov = ji.dwPOV >= 36000u ? 0xFFFFu : (ji.dwPOV / 4500u);
                    mix((static_cast<uint64_t>(id) << 40) | ji.dwButtons);
                    mix((static_cast<uint64_t>(axis(ji.dwXpos)) << 24) |
                        (static_cast<uint64_t>(axis(ji.dwYpos)) << 16) |
                        (static_cast<uint64_t>(axis(ji.dwZpos)) << 8) |
                        static_cast<uint64_t>(axis(ji.dwRpos)));
                    mix(pov);
                }
            }
        }
        return h;
    }

private:
    void try_bind_sdl3() noexcept
    {
        HMODULE sdl = GetModuleHandleW(L"SDL3.dll");
        if (!sdl)
            return;
        sdl_get_gamepads_ = reinterpret_cast<SdlGetGamepadsFn>(GetProcAddress(sdl, "SDL_GetGamepads"));
        sdl_from_id_ = reinterpret_cast<SdlGetGamepadFromIdFn>(GetProcAddress(sdl, "SDL_GetGamepadFromID"));
        sdl_btn_ = reinterpret_cast<SdlGetGamepadButtonFn>(GetProcAddress(sdl, "SDL_GetGamepadButton"));
        sdl_axis_ = reinterpret_cast<SdlGetGamepadAxisFn>(GetProcAddress(sdl, "SDL_GetGamepadAxis"));
        sdl_free_ = reinterpret_cast<SdlFreeFn>(GetProcAddress(sdl, "SDL_free"));
    }

    XInputGetStateFn xinput_ = nullptr;
    JoyGetPosExFn joy_ = nullptr;
    SdlGetGamepadsFn sdl_get_gamepads_ = nullptr;
    SdlGetGamepadFromIdFn sdl_from_id_ = nullptr;
    SdlGetGamepadButtonFn sdl_btn_ = nullptr;
    SdlGetGamepadAxisFn sdl_axis_ = nullptr;
    SdlFreeFn sdl_free_ = nullptr;
};

// ---- Cursor hide hook (WH_CALLWNDPROCRET) -----------------------------------

std::atomic<bool> g_hide_cursor{false};
std::atomic<bool> g_restore_cursor{false};
std::atomic<HCURSOR> g_saved_cursor{nullptr};
std::atomic<bool> g_cursor_refresh_pending{false};
std::atomic<HHOOK> g_cursor_hook{nullptr};
std::atomic<HWND> g_cursor_hwnd{nullptr};

LRESULT CALLBACK after_window_message(int code, WPARAM wparam, LPARAM lparam)
{
    if (code >= 0 && lparam != 0) {
        const auto* m = reinterpret_cast<const CWPRETSTRUCT*>(lparam);
        const uint32_t hit = static_cast<uint32_t>(m->lParam & 0xFFFF);
        if (m->message == WM_SETCURSOR && hit == HTCLIENT) {
            if (g_hide_cursor.load(std::memory_order_relaxed)) {
                if (HCURSOR cur = GetCursor()) {
                    g_saved_cursor.store(cur, std::memory_order_relaxed);
                }
                SetCursor(nullptr);
            } else if (g_restore_cursor.exchange(false, std::memory_order_acq_rel)) {
                if (GetCursor() == nullptr) {
                    const HCURSOR saved = g_saved_cursor.load(std::memory_order_relaxed);
                    SetCursor(saved != nullptr ? saved : LoadCursorW(nullptr, MAKEINTRESOURCEW(32512)));
                }
            }
        }
    }
    return CallNextHookEx(g_cursor_hook.load(std::memory_order_relaxed), code, wparam, lparam);
}

void ensure_cursor_hook(HWND hwnd) noexcept
{
    g_cursor_hwnd.store(hwnd, std::memory_order_release);
    if (g_cursor_hook.load(std::memory_order_acquire) != nullptr)
        return;
    const DWORD tid = GetWindowThreadProcessId(hwnd, nullptr);
    if (tid == 0)
        return;
    HMODULE self = nullptr;
    if (!GetModuleHandleExW(GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
                            reinterpret_cast<LPCWSTR>(&after_window_message), &self)) {
        return;
    }
    if (HHOOK hook = SetWindowsHookExW(WH_CALLWNDPROCRET, &after_window_message, self, tid)) {
        g_cursor_hook.store(hook, std::memory_order_release);
    }
}

bool send_cursor_refresh(HWND hwnd) noexcept
{
    if (hwnd == nullptr || !IsWindow(hwnd))
        return true;
    const LPARAM lparam = static_cast<LPARAM>((static_cast<uintptr_t>(WM_MOUSEMOVE) << 16) | (HTCLIENT & 0xFFFF));
    DWORD_PTR ignored = 0;
    return SendMessageTimeoutW(hwnd, WM_SETCURSOR, reinterpret_cast<WPARAM>(hwnd), lparam,
                               SMTO_ABORTIFHUNG, 100, &ignored) != 0;
}

void uninstall_cursor_hook() noexcept
{
    const bool was_hidden = g_hide_cursor.exchange(false, std::memory_order_acq_rel);
    g_cursor_refresh_pending.store(false, std::memory_order_release);
    const HWND hwnd = g_cursor_hwnd.exchange(nullptr, std::memory_order_acq_rel);
    if (was_hidden && hwnd != nullptr) {
        g_restore_cursor.store(true, std::memory_order_release);
        (void)send_cursor_refresh(hwnd);
    }
    g_restore_cursor.store(false, std::memory_order_release);
    g_saved_cursor.store(nullptr, std::memory_order_release);
    if (HHOOK h = g_cursor_hook.exchange(nullptr, std::memory_order_acq_rel)) {
        UnhookWindowsHookEx(h);
    }
}

void set_cursor_hidden(HWND hwnd, bool hide) noexcept
{
    g_cursor_hwnd.store(hwnd, std::memory_order_release);
    const bool prev = g_hide_cursor.exchange(hide, std::memory_order_acq_rel);
    if (prev == hide && !g_cursor_refresh_pending.load(std::memory_order_acquire))
        return;
    g_restore_cursor.store(!hide, std::memory_order_release);
    const bool delivered = send_cursor_refresh(hwnd);
    g_cursor_refresh_pending.store(!delivered, std::memory_order_release);
}

// ---- Background-safe title screen detection & skip injection ----------------

constexpr int kTitleRgb[3] = {32, 32, 44};
constexpr int kTitleTol = 16;
constexpr int kTitleBlueTol = 18;
constexpr uint32_t kTitleMinHits = 6u;
constexpr uint64_t kTitleFlatMs = 1000;
constexpr uint64_t kTitleRetryMs = 1500;
constexpr uint32_t kTitleMaxTries = 12;
constexpr uint64_t kTitleGiveUpMs = 180000;
constexpr uint64_t kPadHoldMs = 150;
constexpr uint32_t kPadABit = 0x4u;
constexpr UINT kPwRenderFullContent = 0x00000002u;

struct HostPadState {
    uint32_t buttons;
    float lt, rt, lx, ly, rx, ry;
};
using PadStateFn = bool(WINAPI*)(void*, HostPadState*);

std::atomic<uint32_t> g_inject_pad_buttons{0};
std::atomic<PadStateFn> g_orig_pad_state{nullptr};

bool WINAPI hooked_pad_state(void* self_ptr, HostPadState* out)
{
    const PadStateFn orig = g_orig_pad_state.load(std::memory_order_acquire);
    if (!orig)
        return false;
    const bool ok = orig(self_ptr, out);
    const uint32_t inject = g_inject_pad_buttons.load(std::memory_order_acquire);
    if (ok && out && inject != 0u) {
        out->buttons |= inject;
    }
    return ok;
}

uintptr_t* find_gameinput_reading_table_in_module(HMODULE mod) noexcept
{
    constexpr size_t kKeyCount = 14;
    constexpr size_t kKeyState = 15;
    constexpr size_t kPadState = 22;
    constexpr size_t kMaxSections = 64;

    const auto base = reinterpret_cast<uintptr_t>(mod);
    if (base == 0)
        return nullptr;

    struct Range {
        uintptr_t lo = 0;
        uintptr_t hi = 0;
    };
    Range code[kMaxSections]{};
    Range data[kMaxSections]{};
    size_t code_n = 0;
    size_t data_n = 0;
    uintptr_t* matched = nullptr;
    size_t match_count = 0;

    __try {
        const auto* dos = reinterpret_cast<const IMAGE_DOS_HEADER*>(base);
        const auto* nt = reinterpret_cast<const IMAGE_NT_HEADERS64*>(base + static_cast<size_t>(dos->e_lfanew));
        const auto* sec = IMAGE_FIRST_SECTION(nt);
        for (WORD i = 0; i < nt->FileHeader.NumberOfSections; ++i) {
            const uintptr_t lo = base + sec[i].VirtualAddress;
            const uintptr_t hi = lo + sec[i].Misc.VirtualSize;
            if ((sec[i].Characteristics & IMAGE_SCN_MEM_EXECUTE) != 0) {
                if (code_n < kMaxSections)
                    code[code_n++] = {lo, hi};
            } else if ((sec[i].Characteristics & IMAGE_SCN_MEM_READ) != 0) {
                if (data_n < kMaxSections)
                    data[data_n++] = {lo, hi};
            }
        }
        auto in_code = [&](uintptr_t a) {
            for (size_t i = 0; i < code_n; ++i) {
                if (a >= code[i].lo && a < code[i].hi)
                    return true;
            }
            return false;
        };
        for (size_t d = 0; d < data_n; ++d) {
            uintptr_t addr = (data[d].lo + 7u) & ~uintptr_t{7u};
            while (addr + 25u * sizeof(uintptr_t) <= data[d].hi) {
                const auto* p = reinterpret_cast<const uintptr_t*>(addr);
                const uintptr_t none = p[7];
                bool ok = in_code(none);
                if (ok) {
                    constexpr size_t kSame[] = {7, 8, 9, 10, 11, 12, 13, 16, 17, 18, 19, 20, 21, 23, 24};
                    for (size_t idx : kSame) {
                        if (p[idx] != none) {
                            ok = false;
                            break;
                        }
                    }
                }
                if (ok) {
                    const uintptr_t s0 = p[0], s3 = p[3], kc = p[kKeyCount], ks = p[kKeyState], ps = p[kPadState];
                    ok = (s0 != none && in_code(s0)) && (s3 != none && in_code(s3)) &&
                         (kc != none && in_code(kc)) && (ks != none && in_code(ks)) &&
                         (ps != none && in_code(ps)) && kc != ks && ks != ps;
                }
                if (ok) {
                    matched = reinterpret_cast<uintptr_t*>(addr);
                    ++match_count;
                }
                addr += sizeof(uintptr_t);
            }
        }
        return match_count == 1 ? matched : nullptr;
    } __except (EXCEPTION_EXECUTE_HANDLER) {
        return nullptr;
    }
}

uintptr_t* find_gameinput_reading_table() noexcept
{
    if (uintptr_t* found = find_gameinput_reading_table_in_module(GetModuleHandleW(nullptr)))
        return found;
    // On statically converted native runner builds, the GameInput reading vtable
    // resides in the host runtime DLL rather than the main executable.
    constexpr const wchar_t* kRuntimeDlls[] = {
        L"larp_runtime.dll",
        L"larp_hal.dll",
    };
    for (const wchar_t* dll : kRuntimeDlls) {
        if (HMODULE mod = GetModuleHandleW(dll)) {
            if (uintptr_t* found = find_gameinput_reading_table_in_module(mod))
                return found;
        }
    }
    return nullptr;
}

bool ensure_pad_hook() noexcept
{
    if (g_orig_pad_state.load(std::memory_order_acquire) != nullptr)
        return true;
    uintptr_t* table = find_gameinput_reading_table();
    if (!table)
        return false;
    uintptr_t* slot = table + 22;
    DWORD old_prot = 0;
    if (!VirtualProtect(slot, sizeof(uintptr_t), PAGE_READWRITE, &old_prot))
        return false;
    g_orig_pad_state.store(reinterpret_cast<PadStateFn>(*slot), std::memory_order_release);
    *slot = reinterpret_cast<uintptr_t>(&hooked_pad_state);
    VirtualProtect(slot, sizeof(uintptr_t), old_prot, &old_prot);
    return true;
}

bool pixel_matches_title(int r, int g, int b) noexcept
{
    // Require a clear blue bias before either branch so neutral grey frames
    // (e.g. RGB(32, 32, 32)) are always rejected.
    if (b < r + 4 || b < g + 4)
        return false;
    const bool near_sdr = std::abs(r - kTitleRgb[0]) <= kTitleTol &&
                          std::abs(g - kTitleRgb[1]) <= kTitleTol &&
                          std::abs(b - kTitleRgb[2]) <= kTitleBlueTol;
    const bool dark_slate = r >= 12 && r <= 72 && std::abs(r - g) <= 10 && b <= 96;
    return near_sdr || dark_slate;
}

// Samples a 3x3 interior grid (inset away from corner overlays/perf HUDs and the
// bottom prompt bar) via PrintWindow(PW_RENDERFULLCONTENT), falling back to desktop
// GetDC when focused if PrintWindow returns blank.
bool sample_title_screen_bg(HWND hwnd, bool focused) noexcept
{
    RECT rc{};
    if (!GetClientRect(hwnd, &rc) || rc.right < 200 || rc.bottom < 200)
        return false;

    const int w = rc.right - rc.left;
    const int h = rc.bottom - rc.top;
    const int xs[3] = {
        std::clamp(w * 12 / 100, 10, w - 1),
        std::clamp(w / 2, 10, w - 1),
        std::clamp(w * 88 / 100, 10, w - 1),
    };
    const int ys[3] = {
        std::clamp(h * 14 / 100, 10, h - 1),
        std::clamp(h * 46 / 100, 10, h - 1),
        std::clamp(h * 78 / 100, 10, h - 1),
    };

    HDC screen_dc = GetDC(nullptr);
    if (!screen_dc)
        return false;

    bool matched = false;
    HDC mem_dc = CreateCompatibleDC(screen_dc);
    if (mem_dc) {
        BITMAPINFO bmi{};
        bmi.bmiHeader.biSize = sizeof(BITMAPINFOHEADER);
        bmi.bmiHeader.biWidth = w;
        bmi.bmiHeader.biHeight = -h; // top-down
        bmi.bmiHeader.biPlanes = 1;
        bmi.bmiHeader.biBitCount = 32;
        bmi.bmiHeader.biCompression = BI_RGB;
        void* bits = nullptr;
        HBITMAP dib = CreateDIBSection(mem_dc, &bmi, DIB_RGB_COLORS, &bits, nullptr, 0);
        if (dib && bits) {
            HGDIOBJ prev = SelectObject(mem_dc, dib);
            if (PrintWindow(hwnd, mem_dc, PW_CLIENTONLY | kPwRenderFullContent)) {
                const auto* px = static_cast<const uint8_t*>(bits);
                uint32_t hits = 0;
                for (int i = 0; i < 9; ++i) {
                    const int x = xs[i % 3];
                    const int y = ys[i / 3];
                    const size_t off = (static_cast<size_t>(y) * static_cast<size_t>(w) + static_cast<size_t>(x)) * 4u;
                    if (pixel_matches_title(px[off + 2], px[off + 1], px[off + 0]))
                        ++hits;
                }
                matched = hits >= kTitleMinHits;
            }
            SelectObject(mem_dc, prev);
        }
        if (dib)
            DeleteObject(dib);
        DeleteDC(mem_dc);
    }

    if (!matched && focused) {
        POINT origin{0, 0};
        if (ClientToScreen(hwnd, &origin)) {
            uint32_t hits = 0;
            for (int i = 0; i < 9; ++i) {
                const int x = origin.x + xs[i % 3];
                const int y = origin.y + ys[i / 3];
                const COLORREF c = GetPixel(screen_dc, x, y);
                if (c != CLR_INVALID &&
                    pixel_matches_title(static_cast<int>(c & 0xFF), static_cast<int>((c >> 8) & 0xFF),
                                        static_cast<int>((c >> 16) & 0xFF))) {
                    ++hits;
                }
            }
            matched = hits >= kTitleMinHits;
        }
    }

    ReleaseDC(nullptr, screen_dc);
    return matched;
}

void post_bg_key_tap(HWND hwnd, WPARAM vk, uint32_t scancode) noexcept
{
    const LPARAM lp_down = static_cast<LPARAM>(1u | (scancode << 16));
    const LPARAM lp_up = static_cast<LPARAM>(1u | (scancode << 16) | (1u << 30) | (1u << 31));
    PostMessageW(hwnd, WM_KEYDOWN, vk, lp_down);
    Sleep(60);
    PostMessageW(hwnd, WM_KEYUP, vk, lp_up);
}

} // namespace

void QolWorker::start(bool hide_cursor, bool auto_skip_intro, LogFn log_fn, void* log_user)
{
    if (!hide_cursor && !auto_skip_intro)
        return;
    if (thread_.joinable())
        return;
    hide_cursor_.store(hide_cursor, std::memory_order_release);
    auto_skip_intro_ = auto_skip_intro;
    log_fn_ = log_fn;
    log_user_ = log_user;
    stop_flag_.store(false, std::memory_order_release);
    gameplay_started_.store(false, std::memory_order_release);

    thread_ = std::thread([this]() {
        auto log_msg = [this](const char* msg) {
            if (log_fn_)
                log_fn_(log_user_, msg);
        };
        log_msg("qol: worker started");

        PadReader pad;
        bool pad_loaded = false;
        bool cursor_was_enabled = false;
        if (hide_cursor_.load(std::memory_order_acquire)) {
            pad.load();
            pad_loaded = true;
            cursor_was_enabled = true;
        }

        bool init_input = false;
        DWORD last_kbm_time = 0;
        uint64_t last_pad_sig = 0;
        POINT last_cursor_pos{};
        bool have_cursor_pos = false;
        bool pad_active = false;

        uint64_t window_since = 0;
        uint64_t flat_since = 0;
        uint64_t last_try = 0;
        uint64_t pad_until = 0;
        uint32_t tries = 0;
        bool seen_title = false;
        bool title_done = !auto_skip_intro_;
        bool tried_pad_hook = false;

        while (!stop_flag_.load(std::memory_order_acquire)) {
            const uint64_t now = GetTickCount64();
            if (pad_until != 0 && now >= pad_until) {
                g_inject_pad_buttons.store(0u, std::memory_order_release);
                pad_until = 0;
            }

            HWND hwnd = find_game_window();
            if (hwnd) {
                if (window_since == 0)
                    window_since = now;

                const bool want_hide = hide_cursor_.load(std::memory_order_acquire);
                if (want_hide) {
                    if (!pad_loaded) {
                        pad.load();
                        pad_loaded = true;
                    }
                    cursor_was_enabled = true;
                    ensure_cursor_hook(hwnd);
                    LASTINPUTINFO li{};
                    li.cbSize = sizeof(li);
                    GetLastInputInfo(&li);
                    const uint64_t sig = pad.signature();
                    POINT cur_pos{};
                    const bool got_cursor_pos = GetCursorPos(&cur_pos) != 0;
                    bool mouse_moved = false;
                    if (got_cursor_pos) {
                        if (have_cursor_pos) {
                            const int64_t dx = static_cast<int64_t>(cur_pos.x) - static_cast<int64_t>(last_cursor_pos.x);
                            const int64_t dy = static_cast<int64_t>(cur_pos.y) - static_cast<int64_t>(last_cursor_pos.y);
                            mouse_moved = (dx * dx + dy * dy) > 4;
                        }
                        last_cursor_pos = cur_pos;
                        have_cursor_pos = true;
                    }
                    if (!init_input) {
                        init_input = true;
                        last_kbm_time = li.dwTime;
                        last_pad_sig = sig;
                    } else {
                        const bool kbm_moved = (li.dwTime != last_kbm_time) || mouse_moved;
                        const bool pad_moved = sig != last_pad_sig;
                        last_kbm_time = li.dwTime;
                        last_pad_sig = sig;
                        // A separate WinMM pad may be present alongside XInput.
                        // Give direct mouse motion priority over simultaneous HID noise.
                        if (pad_moved && !mouse_moved)
                            pad_active = true;
                        else if (kbm_moved)
                            pad_active = false;
                    }
                } else {
                    have_cursor_pos = false;
                }

                if (!title_done) {
                    if (gameplay_started_.load(std::memory_order_acquire)) {
                        title_done = true;
                        log_msg("qol: gameplay started; auto_skip_intro finished");
                    } else {
                        const bool focused = GetForegroundWindow() == hwnd;
                        const bool flat = sample_title_screen_bg(hwnd, focused);
                        if (flat) {
                            if (!seen_title) {
                                seen_title = true;
                                log_msg("qol: startup title screen detected (background-safe)");
                            }
                            if (flat_since == 0)
                                flat_since = now;
                            if (tries < kTitleMaxTries && (now - flat_since) >= kTitleFlatMs &&
                                (now - last_try) >= kTitleRetryMs) {
                                last_try = now;
                                ++tries;
                                if (!tried_pad_hook) {
                                    tried_pad_hook = true;
                                    (void)ensure_pad_hook();
                                }
                                if (g_orig_pad_state.load(std::memory_order_acquire) != nullptr) {
                                    g_inject_pad_buttons.store(kPadABit, std::memory_order_release);
                                    pad_until = now + kPadHoldMs;
                                }
                                // Background-safe keyboard skip directly to game HWND (never steals focus).
                                if (g_orig_pad_state.load(std::memory_order_acquire) == nullptr || tries > 2) {
                                    post_bg_key_tap(hwnd, VK_LSHIFT, 0x2Au);
                                    post_bg_key_tap(hwnd, VK_RETURN, 0x1Cu);
                                }
                            }
                        } else {
                            flat_since = 0;
                            if ((seen_title && tries > 0) || (now - window_since) >= kTitleGiveUpMs) {
                                title_done = true;
                                log_msg("qol: startup title watcher finished");
                            }
                        }
                    }
                }

                if (want_hide) {
                    set_cursor_hidden(hwnd, pad_active);
                } else if (cursor_was_enabled) {
                    set_cursor_hidden(hwnd, false);
                    if (!g_cursor_refresh_pending.load(std::memory_order_acquire))
                        cursor_was_enabled = false;
                }
            }

            std::this_thread::sleep_for(std::chrono::milliseconds(33));
        }

        g_inject_pad_buttons.store(0u, std::memory_order_release);
        uninstall_cursor_hook();
    });
}

void QolWorker::set_hide_cursor(bool enabled) noexcept
{
    hide_cursor_.store(enabled, std::memory_order_release);
}

void QolWorker::notify_gameplay_started() noexcept
{
    gameplay_started_.store(true, std::memory_order_release);
}

void QolWorker::stop() noexcept
{
    stop_flag_.store(true, std::memory_order_release);
    if (thread_.joinable())
        thread_.join();
    g_inject_pad_buttons.store(0u, std::memory_order_release);
    uninstall_cursor_hook();
}

} // namespace vise::core

#else

namespace vise::core {
void QolWorker::start(bool, bool, LogFn, void*) {}
void QolWorker::set_hide_cursor(bool) noexcept {}
void QolWorker::notify_gameplay_started() noexcept {}
void QolWorker::stop() noexcept {}
} // namespace vise::core

#endif
