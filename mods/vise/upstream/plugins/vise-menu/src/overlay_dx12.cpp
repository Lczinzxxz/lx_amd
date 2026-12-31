#include "overlay_dx12.hpp"

#include "hid_gamepad.hpp"
#include "input_nav.hpp"
#include "menu_i18n.hpp"
#include "menu_settings.hpp"
#include "menu_ui.hpp"
#include "plugin_menu_registry.hpp"

#include <vise/dx12_hook_discovery.hpp>
#include <vise/dx12_imgui_overlay.hpp>
#include <vise/overlay_boot_gate.hpp>

#include "overlay_boot_wait.hpp"

#include <imgui.h>

#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#ifndef NOMINMAX
#define NOMINMAX
#endif
#include <windows.h>

#include <chrono>
#include <cstdint>
#include <cstdlib>
#include <cstring>
#include <algorithm>
#include <cmath>
#include <filesystem>
#include <string>
#include <unordered_map>
#include <vector>

namespace vise_menu {

namespace {

using Clock = std::chrono::steady_clock;

constexpr DWORD kSndAsync = 0x0001u;
constexpr DWORD kSndNoDefault = 0x0002u;
constexpr DWORD kSndMemory = 0x0004u;

bool key_down(int vk) noexcept {
    return vk > 0 && vk < 256 && (GetAsyncKeyState(vk) & 0x8000) != 0;
}

// XInput, resolved at runtime: the VISE proxy's raw-state export preferred so
// the menu still sees buttons the trainer suppresses for the game.
struct XInputGamepadRaw {
    WORD wButtons;
    BYTE bLeftTrigger;
    BYTE bRightTrigger;
    SHORT sThumbLX;
    SHORT sThumbLY;
    SHORT sThumbRX;
    SHORT sThumbRY;
};
struct XInputStateRaw {
    DWORD dwPacketNumber;
    XInputGamepadRaw Gamepad;
};
static_assert(sizeof(XInputStateRaw) == 16);

using XInputGetStateFn = DWORD(WINAPI*)(DWORD, XInputStateRaw*);
using XInputSetSuppressMaskFn = void(WINAPI*)(std::uint16_t);

class XInputPad {
public:
    XInputPad() {
        static constexpr const wchar_t* kDlls[] = {
            L"xinput1_4.dll", L"xinput1_3.dll", L"xinput9_1_0.dll",
        };
        for (const wchar_t* dll : kDlls) {
            module_ = LoadLibraryW(dll);
            if (module_ == nullptr) {
                continue;
            }
            get_state_ = reinterpret_cast<XInputGetStateFn>(
                GetProcAddress(module_, "vise_xinput_get_raw_state"));
            raw_available_ = get_state_ != nullptr;
            if (get_state_ == nullptr) {
                get_state_ = reinterpret_cast<XInputGetStateFn>(
                    GetProcAddress(module_, "XInputGetState"));
            }
            set_suppress_mask_ = reinterpret_cast<XInputSetSuppressMaskFn>(
                GetProcAddress(module_, "vise_xinput_set_suppress_mask"));
            set_state_ = reinterpret_cast<XInputSetStateFn>(
                GetProcAddress(module_, "XInputSetState"));
            if (get_state_ != nullptr) {
                break;
            }
            FreeLibrary(module_);
            module_ = nullptr;
        }
    }
    ~XInputPad() {
        shutdown();
        if (module_ != nullptr) {
            FreeLibrary(module_);
        }
    }
    XInputPad(const XInputPad&) = delete;
    XInputPad& operator=(const XInputPad&) = delete;

    void shutdown() noexcept {
        sdl3_.shutdown();
    }

    void vibrate(std::uint16_t left, std::uint16_t right, std::uint32_t duration_ms = 32u) {
        if (active_backend_ == GamepadBackend::Hid) {
            return;
        }
        if (active_backend_ == GamepadBackend::Sdl3) {
            if (left != 0u || right != 0u) {
                sdl3_.rumble(left, right, duration_ms);
            }
            return;
        }
        if (set_state_ == nullptr || !has_slot_) {
            return;
        }
        struct Vibration { WORD left; WORD right; } vib{left, right};
        set_state_(active_slot_, &vib);
    }

    // Hides the given buttons from the game's XInputGetState (the VISE proxy
    // keeps them visible to poll() through its raw-state export).
    void set_suppress_mask(std::uint16_t mask) const {
        // Only when the raw reader exists: otherwise the mask would hide the
        // buttons from the menu too.
        if (set_suppress_mask_ != nullptr && raw_available_) {
            set_suppress_mask_(mask);
        }
    }

    // Merges dynamic SDL3 (DualSense/DualShock/Switch) with XInput (Xbox).
    [[nodiscard]] bool poll_snapshot(std::int64_t now_ms, GamepadSnapshot& out) noexcept {
        out = GamepadSnapshot{};
        GamepadSnapshot xi_snap{};
        if (get_state_ != nullptr) {
            for (DWORD slot = 0; slot < 4u; ++slot) {
                XInputStateRaw state{};
                if (get_state_(slot, &state) == ERROR_SUCCESS) {
                    active_slot_ = slot;
                    has_slot_ = true;
                    xi_snap = make_xinput_gamepad_snapshot(
                        state.Gamepad.wButtons,
                        state.Gamepad.bLeftTrigger,
                        state.Gamepad.bRightTrigger,
                        state.Gamepad.sThumbLX,
                        state.Gamepad.sThumbLY,
                        state.Gamepad.sThumbRX,
                        state.Gamepad.sThumbRY);
                    break;
                }
            }
        }

        GamepadSnapshot sdl_snap{};
        try {
            (void)sdl3_.poll(now_ms, sdl_snap);
        } catch (...) {
            sdl_snap = GamepadSnapshot{};
        }

        out = merge_gamepad_snapshots(sdl_snap, xi_snap, last_active_backend_);
        if (out.connected) {
            if (out.has_any_activity()) {
                last_active_backend_ = out.backend;
            }
            active_backend_ = out.backend;
            return true;
        }
        active_backend_ = GamepadBackend::None;
        return false;
    }

private:
    HMODULE module_ = nullptr;
    XInputGetStateFn get_state_ = nullptr;
    XInputSetSuppressMaskFn set_suppress_mask_ = nullptr;
    using XInputSetStateFn = DWORD(WINAPI*)(DWORD, void*);
    XInputSetStateFn set_state_ = nullptr;
    mutable DWORD active_slot_ = 0;
    mutable bool has_slot_ = false;
    bool raw_available_ = false;
    NativeGamepadPoller sdl3_{};
    GamepadBackend active_backend_ = GamepadBackend::None;
    GamepadBackend last_active_backend_ = GamepadBackend::None;
};


// In-memory IAT guard on the host runner's USER32.dll!GetAsyncKeyState import:
// runners that poll keyboard state directly (rather than through window
// messages) still see the menu's keys as up while it is open. Only the host
// executable's slot is patched, never our own.
using HostGetAsyncKeyStateFn = SHORT(WINAPI*)(int);
std::atomic<bool> g_host_menu_open{false};
std::atomic<bool> g_host_filter_active{false};
std::atomic<HostGetAsyncKeyStateFn> g_host_original{nullptr};

SHORT WINAPI hooked_host_get_async_key_state(int vkey) {
    if (vkey >= 0 && g_host_menu_open.load(std::memory_order_acquire) &&
        should_suppress_game_vk(static_cast<std::uint32_t>(vkey), true,
                                g_host_filter_active.load(std::memory_order_acquire))) {
        return 0;
    }
    const auto original = g_host_original.load(std::memory_order_acquire);
    return original ? original(vkey) : 0;
}

class HostKeyIatGuard;
std::atomic<HostKeyIatGuard*> g_host_keys{nullptr};

class HostKeyIatGuard {
public:
    HostKeyIatGuard() { install(); }
    ~HostKeyIatGuard() { uninstall(); }

    void update(bool menu_open, bool filter_active) noexcept {
        g_host_menu_open.store(menu_open, std::memory_order_release);
        g_host_filter_active.store(filter_active, std::memory_order_release);
    }

    void uninstall() noexcept {
        g_host_menu_open.store(false, std::memory_order_release);
        g_host_filter_active.store(false, std::memory_order_release);
        if (slot_ == nullptr) {
            return;
        }
        const auto original = g_host_original.load(std::memory_order_acquire);
        if (original != nullptr) {
            DWORD old_prot = 0;
            if (VirtualProtect(slot_, sizeof(void*), PAGE_READWRITE, &old_prot)) {
                if (*slot_ == reinterpret_cast<void*>(&hooked_host_get_async_key_state)) {
                    *slot_ = reinterpret_cast<void*>(original);
                }
                DWORD ignored = 0;
                VirtualProtect(slot_, sizeof(void*), old_prot, &ignored);
            }
        }
        slot_ = nullptr;
    }

private:
    void install() noexcept {
        HMODULE host = GetModuleHandleW(nullptr);
        if (host == nullptr) {
            return;
        }
        auto* base = reinterpret_cast<std::uint8_t*>(host);
        const auto* dos = reinterpret_cast<const IMAGE_DOS_HEADER*>(base);
        if (dos->e_magic != IMAGE_DOS_SIGNATURE) {
            return;
        }
        const auto* nt = reinterpret_cast<const IMAGE_NT_HEADERS*>(base + dos->e_lfanew);
        if (nt->Signature != IMAGE_NT_SIGNATURE) {
            return;
        }
        const auto& imports = nt->OptionalHeader.DataDirectory[IMAGE_DIRECTORY_ENTRY_IMPORT];
        if (imports.VirtualAddress == 0u || imports.Size == 0u) {
            return;
        }
        auto* desc = reinterpret_cast<const IMAGE_IMPORT_DESCRIPTOR*>(base + imports.VirtualAddress);
        for (; desc->Name != 0u; ++desc) {
            const char* dll = reinterpret_cast<const char*>(base + desc->Name);
            if (dll == nullptr || _stricmp(dll, "user32.dll") != 0) {
                continue;
            }
            const DWORD thunk_rva = desc->OriginalFirstThunk ? desc->OriginalFirstThunk : desc->FirstThunk;
            auto* original_thunk = reinterpret_cast<const IMAGE_THUNK_DATA*>(base + thunk_rva);
            auto* iat_thunk = reinterpret_cast<IMAGE_THUNK_DATA*>(base + desc->FirstThunk);
            for (; original_thunk->u1.AddressOfData != 0u; ++original_thunk, ++iat_thunk) {
                if (IMAGE_SNAP_BY_ORDINAL(original_thunk->u1.Ordinal)) {
                    continue;
                }
                const auto* name = reinterpret_cast<const IMAGE_IMPORT_BY_NAME*>(
                    base + original_thunk->u1.AddressOfData);
                if (std::strcmp(reinterpret_cast<const char*>(name->Name), "GetAsyncKeyState") != 0) {
                    continue;
                }
                auto** slot = reinterpret_cast<void**>(&iat_thunk->u1.Function);
                auto original_fn = reinterpret_cast<HostGetAsyncKeyStateFn>(*slot);
                if (original_fn == nullptr || original_fn == &hooked_host_get_async_key_state) {
                    return;
                }
                g_host_original.store(original_fn, std::memory_order_release);
                DWORD old_prot = 0;
                if (VirtualProtect(slot, sizeof(void*), PAGE_READWRITE, &old_prot)) {
                    *slot = reinterpret_cast<void*>(&hooked_host_get_async_key_state);
                    DWORD ignored = 0;
                    VirtualProtect(slot, sizeof(void*), old_prot, &ignored);
                    slot_ = slot;
                }
                return;
            }
        }
    }

    void** slot_ = nullptr;
};

// Tiny synthesized UI clicks, as the D3D11 overlay plays them.
class MenuSoundPlayer {
public:
    using PlaySoundWFn = BOOL(WINAPI*)(LPCWSTR, HMODULE, DWORD);

    MenuSoundPlayer() {
        winmm_ = LoadLibraryW(L"winmm.dll");
        if (winmm_ != nullptr) {
            play_sound_ = reinterpret_cast<PlaySoundWFn>(GetProcAddress(winmm_, "PlaySoundW"));
        }
        if (play_sound_ != nullptr) {
            wav_open_ = build_tone_wav(520.0f, 780.0f, 42, 0.13f);
            wav_close_ = build_tone_wav(660.0f, 440.0f, 38, 0.12f);
            wav_nav_ = build_tone_wav(880.0f, 880.0f, 14, 0.09f);
            wav_select_ = build_tone_wav(1040.0f, 1180.0f, 24, 0.13f);
            wav_back_ = build_tone_wav(480.0f, 400.0f, 22, 0.11f);
            wav_toggle_on_ = build_tone_wav(740.0f, 990.0f, 26, 0.12f);
            wav_toggle_off_ = build_tone_wav(720.0f, 500.0f, 26, 0.11f);
            wav_slider_ = build_tone_wav(940.0f, 940.0f, 11, 0.08f);
            wav_favorite_ = build_tone_wav(920.0f, 1340.0f, 44, 0.14f);
        }
    }
    ~MenuSoundPlayer() {
        if (play_sound_ != nullptr) {
            (void)play_sound_(nullptr, nullptr, 0u);
        }
        if (winmm_ != nullptr) {
            FreeLibrary(winmm_);
        }
    }
    MenuSoundPlayer(const MenuSoundPlayer&) = delete;
    MenuSoundPlayer& operator=(const MenuSoundPlayer&) = delete;

    void play(MenuSoundEvent ev) const noexcept {
        if (play_sound_ == nullptr) {
            return;
        }
        const std::vector<std::uint8_t>* buffer = nullptr;
        switch (ev) {
            case MenuSoundEvent::Open: buffer = &wav_open_; break;
            case MenuSoundEvent::Close: buffer = &wav_close_; break;
            case MenuSoundEvent::Navigate: buffer = &wav_nav_; break;
            case MenuSoundEvent::Select: buffer = &wav_select_; break;
            case MenuSoundEvent::Back: buffer = &wav_back_; break;
            case MenuSoundEvent::ToggleOn: buffer = &wav_toggle_on_; break;
            case MenuSoundEvent::ToggleOff: buffer = &wav_toggle_off_; break;
            case MenuSoundEvent::SliderStep: buffer = &wav_slider_; break;
            case MenuSoundEvent::Favorite: buffer = &wav_favorite_; break;
            default: return;
        }
        if (buffer != nullptr && !buffer->empty()) {
            (void)play_sound_(reinterpret_cast<LPCWSTR>(buffer->data()), nullptr,
                              kSndMemory | kSndAsync | kSndNoDefault);
        }
    }

private:
    static std::vector<std::uint8_t> build_tone_wav(float freq_start, float freq_end,
                                                    int duration_ms, float gain) {
        constexpr std::uint32_t kSampleRate = 22050u;
        constexpr float kTwoPi = 6.28318530717958647692f;
        const std::uint32_t samples = std::max<std::uint32_t>(
            64u, static_cast<std::uint32_t>((kSampleRate * static_cast<std::uint32_t>(duration_ms)) / 1000u));
        const std::uint32_t data_bytes = samples * sizeof(std::int16_t);
        const std::uint32_t riff_size = 36u + data_bytes;

        std::vector<std::uint8_t> out(44u + data_bytes, 0u);
        auto write_u16 = [&](size_t off, std::uint16_t v) {
            std::memcpy(out.data() + off, &v, sizeof(v));
        };
        auto write_u32 = [&](size_t off, std::uint32_t v) {
            std::memcpy(out.data() + off, &v, sizeof(v));
        };

        std::memcpy(out.data() + 0u, "RIFF", 4u);
        write_u32(4u, riff_size);
        std::memcpy(out.data() + 8u, "WAVEfmt ", 8u);
        write_u32(16u, 16u);
        write_u16(20u, 1u);
        write_u16(22u, 1u);
        write_u32(24u, kSampleRate);
        write_u32(28u, kSampleRate * 2u);
        write_u16(32u, 2u);
        write_u16(34u, 16u);
        std::memcpy(out.data() + 36u, "data", 4u);
        write_u32(40u, data_bytes);

        float phase = 0.0f;
        for (std::uint32_t i = 0u; i < samples; ++i) {
            const float t = static_cast<float>(i) / static_cast<float>(samples);
            const float freq = freq_start + (freq_end - freq_start) * t;
            phase += (kTwoPi * freq) / static_cast<float>(kSampleRate);
            const float attack = std::min(1.0f, t * 18.0f);
            const float decay = std::exp(-4.5f * t);
            const float sample_f = std::sin(phase) * gain * attack * decay;
            const int sample_i = std::clamp(static_cast<int>(std::lround(sample_f * 32767.0f)), -32767, 32767);
            const auto sample_s16 = static_cast<std::int16_t>(sample_i);
            std::memcpy(out.data() + 44u + static_cast<size_t>(i) * 2u, &sample_s16, sizeof(sample_s16));
        }
        return out;
    }

    HMODULE winmm_ = nullptr;
    PlaySoundWFn play_sound_ = nullptr;
    std::vector<std::uint8_t> wav_open_;
    std::vector<std::uint8_t> wav_close_;
    std::vector<std::uint8_t> wav_nav_;
    std::vector<std::uint8_t> wav_select_;
    std::vector<std::uint8_t> wav_back_;
    std::vector<std::uint8_t> wav_toggle_on_;
    std::vector<std::uint8_t> wav_toggle_off_;
    std::vector<std::uint8_t> wav_slider_;
    std::vector<std::uint8_t> wav_favorite_;
};

MenuSoundPlayer& menu_sound() {
    static MenuSoundPlayer player;
    return player;
}

bool g_last_input_was_gamepad = false;
XInputPad* g_pad = nullptr;
std::uint32_t g_pulse_until_ms = 0;
std::uint16_t g_pulse_left = 0;
std::uint16_t g_pulse_right = 0;

// Translate a virtual key using the active Windows keyboard layout (supporting
// Shift, AltGr, CapsLock, '@' / '_', and international layouts), with a US-QWERTY
// fallback when ToUnicode produces no character.
char filter_char_for(int vk, bool shift, bool altgr) noexcept {
    if (vk >= VK_NUMPAD0 && vk <= VK_NUMPAD9) {
        return static_cast<char>('0' + (vk - VK_NUMPAD0));
    }
    BYTE key_state[256]{};
    if (shift) {
        key_state[VK_SHIFT] = 0x80u;
        key_state[VK_LSHIFT] = 0x80u;
    }
    if (altgr) {
        key_state[VK_CONTROL] = 0x80u;
        key_state[VK_LCONTROL] = 0x80u;
        key_state[VK_MENU] = 0x80u;
        key_state[VK_RMENU] = 0x80u;
    }
    if ((GetKeyState(VK_CAPITAL) & 1) != 0) {
        key_state[VK_CAPITAL] = 0x01u;
    }
    wchar_t buf[4]{};
    const UINT scan = MapVirtualKeyW(static_cast<UINT>(vk), MAPVK_VK_TO_VSC);
    // Flag 0x04 preserves kernel dead-key state on Windows 10 1607+.
    const int n = ToUnicode(static_cast<UINT>(vk), scan, key_state, buf, 4, 0x04u);
    if (n == 1 && buf[0] >= 0x20 && buf[0] <= 0x7E) {
        return static_cast<char>(buf[0]);
    }
    if (n < 0) {
        return '\0';
    }
    return altgr ? '\0' : fallback_filter_char_us(vk, shift);
}

bool is_process_foreground() noexcept {
    const HWND fg = GetForegroundWindow();
    if (!fg) {
        return false;
    }
    DWORD fg_pid = 0;
    GetWindowThreadProcessId(fg, &fg_pid);
    return fg_pid == GetCurrentProcessId();
}

std::string read_clipboard_utf8() {
    if (!OpenClipboard(nullptr)) {
        return {};
    }
    std::string out;
    if (HANDLE handle = GetClipboardData(CF_UNICODETEXT)) {
        if (const auto* wtext = static_cast<const wchar_t*>(GlobalLock(handle))) {
            const int len = WideCharToMultiByte(CP_UTF8, 0, wtext, -1, nullptr, 0, nullptr, nullptr);
            if (len > 1) {
                std::string raw(static_cast<std::size_t>(len - 1), '\0');
                WideCharToMultiByte(CP_UTF8, 0, wtext, -1, raw.data(), len - 1, nullptr, nullptr);
                // Strip line breaks/tabs and outer spaces so pasted hashes work cleanly.
                for (char ch : raw) {
                    if (ch == '\r' || ch == '\n') {
                        break;
                    }
                    if (ch == '\t') {
                        out.push_back(' ');
                    } else {
                        out.push_back(ch);
                    }
                }
                while (!out.empty() && out.front() == ' ') out.erase(out.begin());
                while (!out.empty() && out.back() == ' ') out.pop_back();
            }
            GlobalUnlock(handle);
        }
    }
    CloseClipboard();
    return out;
}

} // namespace

// On-demand Win32 GDI Microsoft YaHei glyph atlas uploaded through Dx12ImGuiOverlay's
// live RGBA8 canvas API so Chinese/Unicode glyphs render crisply in DX12 without
// modifying core/ or blocking startup.
struct OverlayDx12::CjkGlyphAtlas {
    static constexpr std::uint32_t kAtlasSize = 1024u;
    static constexpr float kRefFontPx = 28.0f;

    HDC hdc = nullptr;
    HFONT font = nullptr;
    HFONT latin_font = nullptr;
    HFONT korean_font = nullptr;
    HGDIOBJ old_font = nullptr;
    TEXTMETRICW tm{};
    TEXTMETRICW latin_tm{};
    TEXTMETRICW korean_tm{};
    std::vector<std::uint8_t> rgba;
    std::unordered_map<std::uint32_t, FallbackGlyphMetrics> cache;
    std::uint32_t pen_x = 1u;
    std::uint32_t pen_y = 1u;
    std::uint32_t shelf_h = 0u;
    bool dirty = false;

    CjkGlyphAtlas() : rgba(static_cast<std::size_t>(kAtlasSize) * kAtlasSize * 4u, 0u) {
        hdc = CreateCompatibleDC(nullptr);
        if (!hdc) {
            return;
        }
        static constexpr const wchar_t* kCjkFaces[] = {
            L"Microsoft YaHei UI",
            L"Microsoft YaHei",
            L"SimHei",
            L"Segoe UI",
        };
        for (const wchar_t* face : kCjkFaces) {
            font = CreateFontW(
                -static_cast<int>(kRefFontPx), 0, 0, 0, FW_NORMAL, FALSE, FALSE, FALSE,
                DEFAULT_CHARSET, OUT_TT_PRECIS, CLIP_DEFAULT_PRECIS,
                ANTIALIASED_QUALITY, DEFAULT_PITCH | FF_DONTCARE, face);
            if (font) {
                break;
            }
        }
        static constexpr const wchar_t* kLatinCyrFaces[] = {
            L"Segoe UI",
            L"Arial",
            L"Tahoma",
        };
        for (const wchar_t* face : kLatinCyrFaces) {
            latin_font = CreateFontW(
                -static_cast<int>(kRefFontPx), 0, 0, 0, FW_NORMAL, FALSE, FALSE, FALSE,
                DEFAULT_CHARSET, OUT_TT_PRECIS, CLIP_DEFAULT_PRECIS,
                ANTIALIASED_QUALITY, DEFAULT_PITCH | FF_DONTCARE, face);
            if (latin_font) {
                break;
            }
        }
        if (latin_font) {
            old_font = SelectObject(hdc, latin_font);
            GetTextMetricsW(hdc, &latin_tm);
        }
        if (font) {
            HGDIOBJ prev = SelectObject(hdc, font);
            if (!old_font) {
                old_font = prev;
            }
            GetTextMetricsW(hdc, &tm);
        } else if (latin_font) {
            tm = latin_tm;
        }
        korean_font = CreateFontW(
            -static_cast<int>(kRefFontPx), 0, 0, 0, FW_NORMAL, FALSE, FALSE, FALSE,
            HANGEUL_CHARSET, OUT_TT_PRECIS, CLIP_DEFAULT_PRECIS,
            ANTIALIASED_QUALITY, DEFAULT_PITCH | FF_DONTCARE, L"Malgun Gothic");
        if (korean_font) {
            HGDIOBJ prev = SelectObject(hdc, korean_font);
            GetTextMetricsW(hdc, &korean_tm);
            SelectObject(hdc, prev);
        }
    }

    ~CjkGlyphAtlas() {
        if (hdc) {
            if (old_font) {
                SelectObject(hdc, old_font);
                old_font = nullptr;
            }
            if (font) {
                DeleteObject(font);
                font = nullptr;
            }
            if (latin_font) {
                DeleteObject(latin_font);
                latin_font = nullptr;
            }
            if (korean_font) {
                DeleteObject(korean_font);
                korean_font = nullptr;
            }
            DeleteDC(hdc);
            hdc = nullptr;
        }
    }

    CjkGlyphAtlas(const CjkGlyphAtlas&) = delete;
    CjkGlyphAtlas& operator=(const CjkGlyphAtlas&) = delete;

    bool lookup_or_rasterize(std::uint32_t cp, FallbackGlyphMetrics& out) noexcept {
        if (const auto it = cache.find(cp); it != cache.end()) {
            out = it->second;
            return out.valid;
        }
        if (!hdc || (!font && !latin_font && !korean_font) || cp == 0u || cp > 0xFFFFu) {
            return false;
        }

        // Prefer Segoe UI / Arial for Latin-Extended & Cyrillic (< 0x2E80) and YaHei for CJK.
        const bool prefer_latin = (cp < 0x2E80u) && (latin_font != nullptr);
        HFONT primary = prefer_latin ? latin_font : (font ? font : latin_font);
        const TEXTMETRICW* active_tm = prefer_latin ? &latin_tm : (font ? &tm : &latin_tm);
        if (cp >= 0xAC00u && cp <= 0xD7A3u && korean_font) {
            primary = korean_font;
            active_tm = &korean_tm;
        }
        if (!primary) {
            return false;
        }
        SelectObject(hdc, primary);

        MAT2 mat{};
        mat.eM11.value = 1;
        mat.eM22.value = 1;
        GLYPHMETRICS gm{};
        DWORD needed = GetGlyphOutlineW(
            hdc, static_cast<UINT>(cp), GGO_GRAY8_BITMAP, &gm, 0u, nullptr, &mat);
        if (needed == GDI_ERROR) {
            HFONT fallback = (primary == latin_font) ? font : latin_font;
            if (fallback != nullptr && fallback != primary) {
                SelectObject(hdc, fallback);
                active_tm = (fallback == latin_font) ? &latin_tm : &tm;
                needed = GetGlyphOutlineW(
                    hdc, static_cast<UINT>(cp), GGO_GRAY8_BITMAP, &gm, 0u, nullptr, &mat);
            }
        }
        if (needed == GDI_ERROR) {
            cache[cp] = FallbackGlyphMetrics{};
            return false;
        }

        FallbackGlyphMetrics m{};
        m.valid = true;
        m.advance_x = static_cast<float>(gm.gmCellIncX);
        if (m.advance_x <= 0.0f) {
            m.advance_x = kRefFontPx * 0.9f;
        }

        const std::uint32_t bw = gm.gmBlackBoxX;
        const std::uint32_t bh = gm.gmBlackBoxY;
        if (needed > 0u && bw > 0u && bh > 0u && bw < kAtlasSize - 2u && bh < kAtlasSize - 2u) {
            std::vector<std::uint8_t> buf(needed, 0u);
            if (GetGlyphOutlineW(hdc, static_cast<UINT>(cp), GGO_GRAY8_BITMAP, &gm,
                                 needed, buf.data(), &mat) != GDI_ERROR) {
                if (pen_x + bw + 2u >= kAtlasSize) {
                    pen_x = 1u;
                    pen_y += shelf_h + 2u;
                    shelf_h = 0u;
                }
                if (pen_y + bh + 2u < kAtlasSize) {
                    const std::uint32_t pitch = (bw + 3u) & ~3u;
                    for (std::uint32_t row = 0u; row < bh; ++row) {
                        for (std::uint32_t col = 0u; col < bw; ++col) {
                            const std::uint32_t gray = std::min<std::uint32_t>(64u, buf[row * pitch + col]);
                            const std::uint8_t alpha = static_cast<std::uint8_t>((gray * 255u + 32u) / 64u);
                            const std::size_t dst =
                                (static_cast<std::size_t>(pen_y + row) * kAtlasSize + (pen_x + col)) * 4u;
                            rgba[dst + 0u] = 255u;
                            rgba[dst + 1u] = 255u;
                            rgba[dst + 2u] = 255u;
                            rgba[dst + 3u] = alpha;
                        }
                    }
                    const float inv = 1.0f / static_cast<float>(kAtlasSize);
                    m.u0 = static_cast<float>(pen_x) * inv;
                    m.v0 = static_cast<float>(pen_y) * inv;
                    m.u1 = static_cast<float>(pen_x + bw) * inv;
                    m.v1 = static_cast<float>(pen_y + bh) * inv;
                    m.x0 = static_cast<float>(gm.gmptGlyphOrigin.x);
                    m.y0 = static_cast<float>(active_tm->tmAscent - gm.gmptGlyphOrigin.y);
                    m.x1 = m.x0 + static_cast<float>(bw);
                    m.y1 = m.y0 + static_cast<float>(bh);

                    pen_x += bw + 2u;
                    shelf_h = std::max(shelf_h, bh);
                    dirty = true;
                }
            }
        }

        cache[cp] = m;
        out = m;
        return m.valid;
    }

    static bool lookup_thunk(void* ctx, std::uint32_t cp, FallbackGlyphMetrics& out) noexcept {
        if (!ctx) return false;
        try {
            return static_cast<CjkGlyphAtlas*>(ctx)->lookup_or_rasterize(cp, out);
        } catch (...) {
            return false;
        }
    }
};

OverlayDx12::OverlayDx12() = default;

OverlayDx12::~OverlayDx12() {
    stop();
}

bool OverlayDx12::start(MenuUi* ui,
                        std::function<HudState()> hud_provider,
                        std::function<void()> on_quick_waypoint,
                        std::function<void()> on_worker_exit,
                        std::function<void()> on_install_failed) {
    if (!ui || installer_.joinable() || running_.load(std::memory_order_acquire)) {
        return false;
    }

    ui_ = ui;
    hud_provider_ = std::move(hud_provider);
    on_quick_waypoint_ = std::move(on_quick_waypoint);
    on_worker_exit_ = std::move(on_worker_exit);

    overlay_ = std::make_unique<vise::core::Dx12ImGuiOverlay>();

    // Fonts live next to larp.exe (bin/viseFonts), not in the process CWD.
    std::filesystem::path exe_dir;
    {
        wchar_t path[MAX_PATH]{};
        const DWORD cap = static_cast<DWORD>(MAX_PATH);
        const DWORD len = GetModuleFileNameW(nullptr, path, cap);
        if (len > 0u && len < cap) {
            exe_dir = std::filesystem::path(path).parent_path();
        }
    }
    if (exe_dir.empty()) {
        std::error_code ec;
        exe_dir = std::filesystem::current_path(ec);
    }
    overlay_->set_asset_root(exe_dir / "viseFonts");

    overlay_->set_render_fn([this]() { render(); });

    ui_->set_feedback_callback([](MenuSoundEvent ev) {
        menu_sound().play(ev);
        if (!g_last_input_was_gamepad) {
            return;
        }
        // Same haptic language as the D3D11 overlay.
        std::uint16_t left = 0;
        std::uint16_t right = 0;
        int duration_ms = 0;
        switch (ev) {
            case MenuSoundEvent::Navigate:
            case MenuSoundEvent::SliderStep:
                right = 5200;
                duration_ms = 22;
                break;
            case MenuSoundEvent::Select:
            case MenuSoundEvent::ToggleOn:
            case MenuSoundEvent::Favorite:
                left = 4200;
                right = 11800;
                duration_ms = 36;
                break;
            case MenuSoundEvent::ToggleOff:
            case MenuSoundEvent::Back:
                right = 7600;
                duration_ms = 26;
                break;
            case MenuSoundEvent::Open:
            case MenuSoundEvent::Close:
                left = 5000;
                right = 9000;
                duration_ms = 32;
                break;
            default:
                return;
        }
        g_pulse_left = left;
        g_pulse_right = right;
        g_pulse_until_ms = GetTickCount() + static_cast<std::uint32_t>(duration_ms);
    });

    // Optional, off by default: a key that toggles the overlay's debug status window.
    // "VISE_STATUS_TOGGLE_VK" takes a VK name (e.g. HOME) or a number.
    char key_buf[64]{};
    const DWORD key_len = GetEnvironmentVariableA("VISE_STATUS_TOGGLE_VK", key_buf,
                                                  static_cast<DWORD>(sizeof(key_buf)));
    const bool has_status_toggle = (key_len > 0u && key_len < sizeof(key_buf));

    vise::core::Dx12ImGuiOverlay::Config cfg{};
    cfg.enable_insert_toggle = false;
    cfg.enable_f2_toggle = false;
    cfg.use_default_window = has_status_toggle;

    if (has_status_toggle) {
        const char* key = key_buf;
        UINT vk = 0u;
        if (_stricmp(key, "HOME") == 0) {
            vk = VK_HOME;
        } else if (_stricmp(key, "END") == 0) {
            vk = VK_END;
        } else if (_stricmp(key, "INSERT") == 0) {
            vk = VK_INSERT;
        } else {
            vk = static_cast<UINT>(std::strtoul(key, nullptr, 10));
        }
        overlay_->set_status_toggle_key(vk);
        // A configured key means the status window starts hidden; the key shows it.
        overlay_->set_status_visible(false);
    }
    overlay_->set_visible(true);

    const auto discard = [this]() {
        ui_->set_feedback_callback({});
        ui_ = nullptr;
        overlay_.reset();
    };

    // Never call D3D12CreateDevice on the plugin-init thread. VODKA has a
    // visible window and D3D12Core loaded while boot shaders are still
    // compiling, and a synchronous probe deadlocks nvwgf2umx. The installer
    // waits for the first script tick plus the settle window, then retries a
    // transient E_OUTOFMEMORY instead of giving up.
    install_pending_.store(true, std::memory_order_release);
    try {
        installer_ = std::jthread([this, cfg, discard, failed = std::move(on_install_failed)](
                                      std::stop_token stop) {
            OverlayBootWait boot = OverlayBootWait::capture();
            bool installed = false;
            try {
                while (!stop.stop_requested()) {
                    if (!boot.settled() || !vise::core::dx12_overlay_ready()) {
                        Sleep(50);
                        continue;
                    }
                    const HRESULT hr = overlay_->install_auto_hook(cfg);
                    if (SUCCEEDED(hr)) {
                        running_.store(true, std::memory_order_release);
                        installed = true;
                        break;
                    }
                    if (vise::core::overlay_device_failure_is_transient(
                            static_cast<std::uint32_t>(hr))) {
                        std::uint32_t slept = 0u;
                        while (slept < vise::core::overlay_probe_retry_ms &&
                               !stop.stop_requested()) {
                            const std::uint32_t remain = vise::core::overlay_probe_retry_ms - slept;
                            const std::uint32_t slice = remain < 50u ? remain : 50u;
                            Sleep(static_cast<DWORD>(slice));
                            slept += slice;
                        }
                        continue;
                    }
                    break;
                }
            } catch (...) {
            }
            install_pending_.store(false, std::memory_order_release);
            if (installed || stop.stop_requested())
                return;

            discard();
            if (!stop.stop_requested() && failed) {
                try {
                    failed();
                } catch (...) {
                }
            }
        });
        return true;
    } catch (...) {
        install_pending_.store(false, std::memory_order_release);
    }

    discard();
    return false;
}

void OverlayDx12::stop() {
    if (installer_.joinable()) {
        installer_.request_stop();
        installer_.join();
    }
    const bool was_running = running_.exchange(false, std::memory_order_acq_rel);
    if (overlay_) {
        overlay_->set_input_swallow(false);
        overlay_->set_text_input_active(false);
        overlay_->uninstall();
    }
    if (ui_) {
        ui_->set_fallback_glyph_provider({});
        ui_->set_feedback_callback({});
    }
    cjk_canvas_id_ = 0u;
    cjk_atlas_.reset();
    if (overlay_) {
        overlay_.reset();
        picture_canvas_ = 0;
        picture_shown_ = 0;
        pictures_.reset();
    }
    if (HostKeyIatGuard* guard = g_host_keys.exchange(nullptr, std::memory_order_acq_rel)) {
        guard->uninstall();
    }
    if (g_pad != nullptr) {
        g_pad->set_suppress_mask(0u);
        g_pad->vibrate(0, 0);
        g_pad->shutdown();
        g_pad = nullptr;
    }
    g_pulse_until_ms = 0u;
    global_overlay_input_state().clear_publisher();
    auto exit_cb = std::move(on_worker_exit_);
    ui_ = nullptr;
    hud_provider_ = nullptr;
    on_quick_waypoint_ = nullptr;
    on_worker_exit_ = nullptr;
    if (was_running && exit_cb) {
        try {
            exit_cb();
        } catch (...) {
        }
    }
}

void OverlayDx12::render() {
    if (!ui_ || !overlay_) {
        return;
    }

    ImGuiIO& io = ImGui::GetIO();

    // Rasterise body glyphs at the density the draw data is scaled by. The banner
    // title is built at 72px (ASCII wordmark) so VISE stays sharp when the UI
    // scale paints it at 50-75px. The swap-chain size is only known once a frame
    // has presented, so this waits for it (and reloads if it changes).
    const auto font_stats = overlay_->stats();
    if (font_stats.width > 0u && font_stats.height > 0u && io.DisplaySize.y > 1.0f) {
        float density = static_cast<float>(font_stats.height) / io.DisplaySize.y;
        if (density < 1.0f) {
            density = 1.0f;
        } else if (density > 4.0f) {
            density = 4.0f;
        }
        if (std::fabs(density - font_density_) > 0.01f) {
            const auto body = overlay_->load_font("LiberationSans-Regular.ttf", 17.0f, density);
            const auto bold = overlay_->load_font("LiberationSans-Bold.ttf", 17.0f, density);
            const auto title = overlay_->load_font("LiberationSans-Bold.ttf", 72.0f, density);
            if (body != 0u) {
                font_body_ = body;
            }
            if (bold != 0u) {
                font_bold_ = bold;
            }
            if (title != 0u) {
                font_title_ = title;
            }
            // Only remember a density that fully registered, so a failure retries.
            if (body != 0u && bold != 0u && title != 0u) {
                font_density_ = density;
            }
        }
    }

    // Keyboard / gamepad navigation, once per frame, from the same thread that
    // presents (safe for GetAsyncKeyState and MenuUi).
    static KbdNavPoller kbd_nav{};
    static auto last = Clock::now();
    const auto now = Clock::now();
    const std::int64_t now_ms =
        std::chrono::duration_cast<std::chrono::milliseconds>(now.time_since_epoch()).count();
    const float dt = std::chrono::duration<float>(now - last).count();
    last = now;

    const MenuSettings cfg = ui_->settings();
    const bool fg = is_process_foreground();
    global_overlay_input_state().publish_from_overlay(fg, &key_down);
    const auto toggle_keys = menu_toggle_keys(cfg.toggle_vk);
    const KbdNavActions kbd = kbd_nav.poll(
        fg,
        ui_->is_open(),
        ui_->is_filter_active(),
        ui_->is_page_searchable(),
        !ui_->filter_text().empty(),
        toggle_keys[0],
        toggle_keys[1],
        menu_home_key_is_free(cfg.toggle_vk),
        now_ms,
        [](int vk) noexcept { return key_down(vk); },
        [](int vk, bool shift, bool altgr) noexcept { return filter_char_for(vk, shift, altgr); });

    if (kbd.any()) {
        g_last_input_was_gamepad = false;
    }
    if (kbd.toggle)           ui_->toggle_open();
    if (kbd.begin_filter)     ui_->begin_filter();
    if (kbd.clear_filter)     ui_->clear_filter();
    if (kbd.up)               ui_->nav_up();
    if (kbd.down)             ui_->nav_down();
    if (kbd.left)             ui_->nav_left();
    if (kbd.right)            ui_->nav_right();
    if (kbd.page_up)          ui_->nav_page_up();
    if (kbd.page_down)        ui_->nav_page_down();
    if (kbd.home)             ui_->nav_home();
    if (kbd.end)              ui_->nav_end();
    if (kbd.select)           ui_->nav_select();
    if (kbd.back)             ui_->nav_back();
    if (kbd.secondary)        ui_->nav_secondary();
    if (kbd.filter_backspace) ui_->filter_backspace();
    if (kbd.filter_paste) {
        const std::string pasted = read_clipboard_utf8();
        if (!pasted.empty()) {
            ui_->filter_push_utf8(pasted);
        }
    }
    for (int i = 0; i < kbd.filter_char_count; ++i) {
        ui_->filter_push_char(kbd.filter_chars[i]);
    }

    // Gamepad: merges dynamic SDL3 (PlayStation DualSense/DualShock/Switch) with XInput (Xbox).
    // Configured combo + L1/LB + D-Pad Right open/close; D-Pad navigates;
    // Cross/A selects, Circle/B backs, L1/R1 pages, Square/Triangle triggers secondary action.
    static XInputPad pad;
    static GamepadNavPoller pad_nav;
    g_pad = &pad;

    GamepadSnapshot pad_snap{};
    const bool pad_connected = pad.poll_snapshot(now_ms, pad_snap);
    ui_->set_active_gamepad(pad_snap.kind, pad_snap.backend, pad_snap.device_name);

    if (fg && cfg.gamepad_enabled && pad_connected) {
        const GamepadNavActions actions = pad_nav.poll_snapshot(
            pad_snap, ui_->is_open(), cfg.gamepad_enabled, cfg.gamepad_combo, now_ms);
        if (actions.any()) {
            g_last_input_was_gamepad = true;
        }
        if (actions.toggle) {
            ui_->toggle_open();
        } else if (ui_->is_open()) {
            if (actions.up)        ui_->nav_up();
            if (actions.down)      ui_->nav_down();
            if (actions.page_up)   ui_->nav_page_up();
            if (actions.page_down) ui_->nav_page_down();
            if (actions.left)      ui_->nav_left();
            if (actions.right)     ui_->nav_right();
            if (actions.select)    ui_->nav_select();
            if (actions.back)      ui_->nav_back();
            if (actions.secondary) ui_->nav_secondary();
        }
    } else {
        pad_nav.reset_all();
    }

    ui_->apply_open_request(fg);
    (void)ui_->apply_dev_actions(fg);

    // Publish final post-input open/filter flags to overlay swallow & IAT guard.
    const bool menu_open = ui_->is_open();
    const bool filter_now = menu_open && ui_->is_filter_active();
    overlay_->set_input_swallow(menu_open);
    overlay_->set_text_input_active(filter_now);
    static HostKeyIatGuard host_keys;
    g_host_keys.store(&host_keys, std::memory_order_release);
    host_keys.update(menu_open, filter_now);

    // Keep the game from also acting on the menu's buttons.
    pad.set_suppress_mask(gamepad_suppress_mask(menu_open, cfg.lock_game_input));
    if (g_pulse_until_ms != 0u) {
        const std::uint32_t tick = GetTickCount();
        if (tick < g_pulse_until_ms) {
            pad.vibrate(g_pulse_left, g_pulse_right, g_pulse_until_ms - tick);
        } else {
            pad.vibrate(0, 0);
            g_pulse_until_ms = 0;
        }
    }

    HudState hud{};
    if (hud_provider_) {
        hud = hud_provider_();
    }

    // larp runs the title at 3840x2160 and presents 1920x1080: the Win32
    // backend reports the window (1080p) while the swapchain backbuffer is the
    // 4K surface, so the UI would draw into the top-left quarter. Take the
    // surface size from the swapchain and let ImGui::Render() project to it.
    // The overlay keeps ImGui in the window's client space and scales its draw
    // data onto the real surface itself, so the menu is laid out and drawn in
    // that same design space.
    const vise::core::Dx12ClientSize client = vise::core::classify_overlay_client_size(
        static_cast<double>(io.DisplaySize.x), static_cast<double>(io.DisplaySize.y));
    if (client.kind != vise::core::Dx12ClientSizeKind::usable)
        return;
    const float screen_w = static_cast<float>(client.width);
    const float screen_h = static_cast<float>(client.height);

    if (!ui_->has_visible_content(hud)) {
        return;
    }

    ImFont* body = font_body_ ? overlay_->custom_font(font_body_) : nullptr;
    ImFont* bold = font_bold_ ? overlay_->custom_font(font_bold_) : nullptr;
    ImFont* title = font_title_ ? overlay_->custom_font(font_title_) : nullptr;

    ImDrawList* dl = ImGui::GetForegroundDrawList();
    FallbackGlyphProvider fb_provider{};
    if (dl && (ui_->is_open() || global_menu_i18n().active_language_needs_cjk())) {
        if (!cjk_atlas_) {
            cjk_atlas_ = std::make_unique<CjkGlyphAtlas>();
            // Pre-warm built-in and community locale names (CJK, Latin-Extended, Cyrillic)
            // so the Language picker renders every option crisply on the first frame.
            const std::string_view warm = "简体中文 한국어 Español Português Deutsch Français Русский";
            std::size_t wpos = 0u;
            std::uint32_t wcp = 0u;
            FallbackGlyphMetrics wm{};
            while (decode_utf8_codepoint(warm, wpos, wcp)) {
                (void)cjk_atlas_->lookup_or_rasterize(wcp, wm);
            }
        }
        if (cjk_canvas_id_ == 0u && cjk_atlas_) {
            cjk_canvas_id_ = overlay_->create_canvas(CjkGlyphAtlas::kAtlasSize, CjkGlyphAtlas::kAtlasSize);
            if (cjk_canvas_id_ != 0u) {
                (void)overlay_->update_canvas(
                    cjk_canvas_id_, cjk_atlas_->rgba.data(), cjk_atlas_->rgba.size(),
                    CjkGlyphAtlas::kAtlasSize * 4u);
                cjk_atlas_->dirty = false;
            }
        }
        if (cjk_canvas_id_ != 0u && cjk_atlas_) {
            // Probe live GPU SRV handle via a clipped 0-alpha 1x1 sentinel draw_canvas call.
            dl->PushClipRect(ImVec2(0.0f, 0.0f), ImVec2(0.0f, 0.0f), false);
            const bool ready = overlay_->draw_canvas(cjk_canvas_id_, -4.0f, -4.0f, 1.0f, 1.0f,
                                                     0.0f, 0.0f, 0.0f, 0.0f);
            dl->PopClipRect();
            if (ready && !dl->CmdBuffer.empty()) {
                const ImTextureID tex = dl->CmdBuffer.back().GetTexID();
                if (tex != 0u) {
                    fb_provider.ctx = cjk_atlas_.get();
                    fb_provider.reference_size_px = CjkGlyphAtlas::kRefFontPx;
                    fb_provider.texture_id = static_cast<std::uint64_t>(tex);
                    fb_provider.lookup_glyph = &CjkGlyphAtlas::lookup_thunk;
                }
            }
        }
    }
    ui_->set_fallback_glyph_provider(fb_provider);

    ui_->render(dl, screen_w, screen_h, title, body, bold, hud, dt,
        [this](art::Picture pic, float x, float y, float w, float h) {
            if (!pictures_) pictures_ = std::make_unique<art::PreviewCache>();
            if (!picture_canvas_ || picture_shown_ != pic.key) {
                const auto frame = pictures_->get(pic);
                if (!frame) return false;
                if (!picture_canvas_)
                    picture_canvas_ = overlay_->create_canvas(art::Frame::width, art::Frame::height);
                if (!picture_canvas_ || !overlay_->update_canvas(picture_canvas_,
                        reinterpret_cast<const uint8_t*>(frame->rgba.data()), frame->rgba.size() * 4,
                        art::Frame::width * 4)) return false;
                picture_shown_ = pic.key;
            }
            return overlay_->draw_canvas(picture_canvas_, x, y, w, h, 1.f, 1.f, 1.f, 1.f);
        });

    // Flush any newly rasterized glyphs on this very same frame before DX12 DrawData renders.
    if (cjk_canvas_id_ != 0u && cjk_atlas_ && cjk_atlas_->dirty) {
        (void)overlay_->update_canvas(
            cjk_canvas_id_, cjk_atlas_->rgba.data(), cjk_atlas_->rgba.size(),
            CjkGlyphAtlas::kAtlasSize * 4u);
        cjk_atlas_->dirty = false;
    }
}

} // namespace vise_menu
