#include "overlay_d3d11.hpp"

#include "hid_gamepad.hpp"
#include "input_nav.hpp"
#include "menu_i18n.hpp"
#include "menu_settings.hpp"
#include "plugin_menu_registry.hpp"

#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#ifndef NOMINMAX
#define NOMINMAX
#endif

#include <Windows.h>
#include <d3d11.h>
#include <dcomp.h>
#include <dwmapi.h>
#include <dxgi1_2.h>
#include <wrl/client.h>

#include <imgui.h>
#include <imgui_impl_dx11.h>
#include "preview_dx11.hpp"
#include <imgui_impl_win32.h>
#include <vise.hpp>

#include "overlay_boot_wait.hpp"
#include "overlay_glyph_ranges.hpp"
#include "external_hud_render.hpp"

#include <algorithm>
#include <array>
#include <chrono>
#include <cmath>
#include <cstdint>
#include <cstdio>
#include <cstring>
#include <cwchar>
#include <exception>
#include <mutex>
#include <string>
#include <type_traits>
#include <vector>

namespace vise_menu {

namespace {

constexpr wchar_t kOverlayClassName[] = L"ViseMenuTransparentOverlayClass";
constexpr std::int64_t kMinGameWindowWidth = 160;
constexpr std::int64_t kMinGameWindowHeight = 120;
constexpr DWORD kSndAsync     = 0x0001u;
constexpr DWORD kSndNoDefault = 0x0002u;
constexpr DWORD kSndMemory    = 0x0004u;

std::mutex g_overlay_lifecycle_mutex;

using Clock = std::chrono::steady_clock;
using Microsoft::WRL::ComPtr;

// Clean-room documented Windows XInput ABI layouts (zero static import).
struct XInputGamepadRaw {
    WORD wButtons;
    BYTE bLeftTrigger;
    BYTE bRightTrigger;
    SHORT sThumbLX;
    SHORT sThumbLY;
    SHORT sThumbRX;
    SHORT sThumbRY;
};
static_assert(sizeof(XInputGamepadRaw) == 12);

struct XInputStateRaw {
    DWORD dwPacketNumber;
    XInputGamepadRaw Gamepad;
};
static_assert(sizeof(XInputStateRaw) == 16);

struct XInputVibrationRaw {
    WORD wLeftMotorSpeed;
    WORD wRightMotorSpeed;
};
static_assert(sizeof(XInputVibrationRaw) == 4);

class XInputDynamic {
public:
    using GetStateFn = DWORD(WINAPI*)(DWORD, XInputStateRaw*);
    using SetStateFn = DWORD(WINAPI*)(DWORD, XInputVibrationRaw*);
    using SetSuppressMaskFn = void(WINAPI*)(std::uint16_t);

    XInputDynamic() {
        static constexpr const wchar_t* kDlls[] = {
            L"xinput1_4.dll",
            L"xinput9_1_0.dll",
            L"xinput1_3.dll",
        };
        for (const wchar_t* dll : kDlls) {
            mod_ = LoadLibraryW(dll);
            if (!mod_) {
                continue;
            }
            // Prefer VISE proxy's unmasked raw state reader when available so masking
            // menu-navigation buttons from the game never blocks vise-menu itself.
            get_state_ = reinterpret_cast<GetStateFn>(GetProcAddress(mod_, "vise_xinput_get_raw_state"));
            // Only mask the host when our own reader bypasses the proxy mask.
            if (get_state_) {
                set_suppress_mask_ = reinterpret_cast<SetSuppressMaskFn>(
                    GetProcAddress(mod_, "vise_xinput_set_suppress_mask"));
            } else {
                get_state_ = reinterpret_cast<GetStateFn>(GetProcAddress(mod_, "XInputGetState"));
            }
            set_state_ = reinterpret_cast<SetStateFn>(GetProcAddress(mod_, "XInputSetState"));
            if (get_state_) {
                break;
            }
            FreeLibrary(mod_);
            mod_ = nullptr;
            get_state_ = nullptr;
            set_state_ = nullptr;
            set_suppress_mask_ = nullptr;
        }
    }

    ~XInputDynamic() {
        set_suppress_mask(0u);
        stop_vibration();
        sdl3_.shutdown();
        if (mod_) {
            FreeLibrary(mod_);
            mod_ = nullptr;
        }
    }

    void set_suppress_mask(std::uint16_t mask) noexcept {
        if (set_suppress_mask_ && mask != last_suppress_mask_) {
            set_suppress_mask_(mask);
            last_suppress_mask_ = mask;
        }
    }

    XInputDynamic(const XInputDynamic&) = delete;
    XInputDynamic& operator=(const XInputDynamic&) = delete;

    [[nodiscard]] bool available() const noexcept {
        return get_state_ != nullptr;
    }

    [[nodiscard]] bool poll_snapshot(std::int64_t now_ms, GamepadSnapshot& out) noexcept {
        out = GamepadSnapshot{};
        GamepadSnapshot xi_snap{};
        if (get_state_ != nullptr) {
            XInputStateRaw st{};
            if (active_slot_ < 4u) {
                if (get_state_(active_slot_, &st) == ERROR_SUCCESS) {
                    xi_snap = make_xinput_gamepad_snapshot(
                        st.Gamepad.wButtons,
                        st.Gamepad.bLeftTrigger,
                        st.Gamepad.bRightTrigger,
                        st.Gamepad.sThumbLX,
                        st.Gamepad.sThumbLY,
                        st.Gamepad.sThumbRX,
                        st.Gamepad.sThumbRY);
                } else {
                    active_slot_ = 4u;
                    last_scan_ms_ = 0;
                }
            }
            if (!xi_snap.connected && (now_ms - last_scan_ms_ >= 500)) {
                last_scan_ms_ = now_ms;
                for (DWORD slot = 0u; slot < 4u; ++slot) {
                    if (get_state_(slot, &st) == ERROR_SUCCESS) {
                        active_slot_ = slot;
                        xi_snap = make_xinput_gamepad_snapshot(
                            st.Gamepad.wButtons,
                            st.Gamepad.bLeftTrigger,
                            st.Gamepad.bRightTrigger,
                            st.Gamepad.sThumbLX,
                            st.Gamepad.sThumbLY,
                            st.Gamepad.sThumbRX,
                            st.Gamepad.sThumbRY);
                        break;
                    }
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

    void trigger_pulse(WORD left_motor, WORD right_motor, std::int64_t now_ms, std::int64_t duration_ms) noexcept {
        if (active_backend_ == GamepadBackend::Hid) {
            return;
        }
        if (active_backend_ == GamepadBackend::Sdl3) {
            const auto dur = static_cast<std::uint32_t>(std::clamp<std::int64_t>(duration_ms, 1, 1000));
            sdl3_.rumble(left_motor, right_motor, dur);
            return;
        }
        if (!set_state_ || active_slot_ >= 4u) {
            return;
        }
        XInputVibrationRaw vib{left_motor, right_motor};
        if (set_state_(active_slot_, &vib) == ERROR_SUCCESS) {
            vibrating_ = true;
            vib_slot_ = active_slot_;
            vib_until_ms_ = now_ms + duration_ms;
        }
    }

    void tick_haptics(std::int64_t now_ms) noexcept {
        if (vibrating_ && now_ms >= vib_until_ms_) {
            stop_vibration();
        }
    }

    void stop_vibration() noexcept {
        if (vibrating_ && set_state_ && vib_slot_ < 4u) {
            XInputVibrationRaw zero{0u, 0u};
            (void)set_state_(vib_slot_, &zero);
        }
        vibrating_ = false;
        vib_slot_ = 4u;
        vib_until_ms_ = 0;
    }

private:
    HMODULE mod_ = nullptr;
    GetStateFn get_state_ = nullptr;
    SetStateFn set_state_ = nullptr;
    SetSuppressMaskFn set_suppress_mask_ = nullptr;
    std::uint16_t last_suppress_mask_ = 0u;
    DWORD active_slot_ = 4u;
    std::int64_t last_scan_ms_ = -1000;
    bool vibrating_ = false;
    DWORD vib_slot_ = 4u;
    std::int64_t vib_until_ms_ = 0;
    NativeGamepadPoller sdl3_{};
    GamepadBackend active_backend_ = GamepadBackend::None;
    GamepadBackend last_active_backend_ = GamepadBackend::None;
};

// In-memory IAT guard on the host runner's USER32.dll!GetAsyncKeyState import.
// Runners such as LARPSLOP / VIctory poll GetAsyncKeyState directly for keyboard-to-gamepad
// translation; patching only the host executable's IAT slot suppresses menu navigation keys
// while vise-menu is open without touching WndProc, mouse cursor handling, or vise-menu's own IAT.
using GetAsyncKeyStateFn = SHORT(WINAPI*)(int);
std::atomic<bool> g_iat_menu_open{false};
std::atomic<bool> g_iat_filter_active{false};
std::atomic<GetAsyncKeyStateFn> g_orig_get_async_key_state{nullptr};

SHORT WINAPI hooked_host_get_async_key_state(int vkey) {
    if (vkey >= 0 && g_iat_menu_open.load(std::memory_order_acquire)) {
        const bool filter = g_iat_filter_active.load(std::memory_order_acquire);
        if (should_suppress_game_vk(static_cast<std::uint32_t>(vkey), true, filter)) {
            return 0;
        }
    }
    const auto orig = g_orig_get_async_key_state.load(std::memory_order_acquire);
    return orig ? orig(vkey) : 0;
}

class HostKeyIatGuard {
public:
    HostKeyIatGuard() {
        install();
    }
    ~HostKeyIatGuard() {
        uninstall();
    }

    void update(bool menu_open, bool filter_active) noexcept {
        g_iat_menu_open.store(menu_open, std::memory_order_release);
        g_iat_filter_active.store(filter_active, std::memory_order_release);
    }

    void uninstall() noexcept {
        g_iat_menu_open.store(false, std::memory_order_release);
        g_iat_filter_active.store(false, std::memory_order_release);
        if (!iat_slot_) {
            return;
        }
        const auto orig = g_orig_get_async_key_state.load(std::memory_order_acquire);
        if (orig) {
            DWORD old_prot = 0;
            if (VirtualProtect(iat_slot_, sizeof(void*), PAGE_READWRITE, &old_prot)) {
                if (*iat_slot_ == reinterpret_cast<void*>(&hooked_host_get_async_key_state)) {
                    *iat_slot_ = reinterpret_cast<void*>(orig);
                }
                DWORD dummy = 0;
                VirtualProtect(iat_slot_, sizeof(void*), old_prot, &dummy);
            }
        }
        iat_slot_ = nullptr;
    }

private:
    void install() noexcept {
        HMODULE host_mod = GetModuleHandleW(nullptr);
        if (!host_mod) {
            return;
        }
        auto* base = reinterpret_cast<std::uint8_t*>(host_mod);
        auto* dos = reinterpret_cast<const IMAGE_DOS_HEADER*>(base);
        if (dos->e_magic != IMAGE_DOS_SIGNATURE) {
            return;
        }
        auto* nt = reinterpret_cast<const IMAGE_NT_HEADERS*>(base + dos->e_lfanew);
        if (nt->Signature != IMAGE_NT_SIGNATURE) {
            return;
        }
        const auto& imp_dir = nt->OptionalHeader.DataDirectory[IMAGE_DIRECTORY_ENTRY_IMPORT];
        if (imp_dir.VirtualAddress == 0 || imp_dir.Size == 0) {
            return;
        }
        auto* desc = reinterpret_cast<const IMAGE_IMPORT_DESCRIPTOR*>(base + imp_dir.VirtualAddress);
        for (; desc->Name != 0; ++desc) {
            const char* dll_name = reinterpret_cast<const char*>(base + desc->Name);
            if (!dll_name || _stricmp(dll_name, "user32.dll") != 0) {
                continue;
            }
            const DWORD orig_rva = desc->OriginalFirstThunk ? desc->OriginalFirstThunk : desc->FirstThunk;
            auto* orig_thunk = reinterpret_cast<const IMAGE_THUNK_DATA*>(base + orig_rva);
            auto* iat_thunk = reinterpret_cast<IMAGE_THUNK_DATA*>(base + desc->FirstThunk);
            for (; orig_thunk->u1.AddressOfData != 0; ++orig_thunk, ++iat_thunk) {
                if (IMAGE_SNAP_BY_ORDINAL(orig_thunk->u1.Ordinal)) {
                    continue;
                }
                auto* imp_name = reinterpret_cast<const IMAGE_IMPORT_BY_NAME*>(
                    base + orig_thunk->u1.AddressOfData);
                if (std::strcmp(reinterpret_cast<const char*>(imp_name->Name), "GetAsyncKeyState") != 0) {
                    continue;
                }
                void** slot = reinterpret_cast<void**>(&iat_thunk->u1.Function);
                auto orig_fn = reinterpret_cast<GetAsyncKeyStateFn>(*slot);
                if (!orig_fn || orig_fn == &hooked_host_get_async_key_state) {
                    return;
                }
                g_orig_get_async_key_state.store(orig_fn, std::memory_order_release);
                DWORD old_prot = 0;
                if (VirtualProtect(slot, sizeof(void*), PAGE_READWRITE, &old_prot)) {
                    *slot = reinterpret_cast<void*>(&hooked_host_get_async_key_state);
                    DWORD dummy = 0;
                    VirtualProtect(slot, sizeof(void*), old_prot, &dummy);
                    iat_slot_ = slot;
                }
                return;
            }
        }
    }

    void** iat_slot_ = nullptr;
};

// Synthesizes tiny in-memory 16-bit PCM WAV UI feedback clicks played asynchronously
// via dynamically loaded winmm.dll::PlaySoundW (zero static link, zero blocking).
class MenuSoundPlayer {
public:
    using PlaySoundWFn = BOOL(WINAPI*)(LPCWSTR, HMODULE, DWORD);

    MenuSoundPlayer() {
        winmm_ = LoadLibraryW(L"winmm.dll");
        if (winmm_) {
            play_sound_ = reinterpret_cast<PlaySoundWFn>(GetProcAddress(winmm_, "PlaySoundW"));
        }
        if (play_sound_) {
            wav_open_       = build_tone_wav(520.0f, 780.0f, 42, 0.13f);
            wav_close_      = build_tone_wav(660.0f, 440.0f, 38, 0.12f);
            wav_nav_        = build_tone_wav(880.0f, 880.0f, 14, 0.09f);
            wav_select_     = build_tone_wav(1040.0f, 1180.0f, 24, 0.13f);
            wav_back_       = build_tone_wav(480.0f, 400.0f, 22, 0.11f);
            wav_toggle_on_  = build_tone_wav(740.0f, 990.0f, 26, 0.12f);
            wav_toggle_off_ = build_tone_wav(720.0f, 500.0f, 26, 0.11f);
            wav_slider_     = build_tone_wav(940.0f, 940.0f, 11, 0.08f);
            wav_favorite_   = build_tone_wav(920.0f, 1340.0f, 44, 0.14f);
        }
    }

    ~MenuSoundPlayer() {
        if (play_sound_) {
            (void)play_sound_(nullptr, nullptr, 0u);
        }
        if (winmm_) {
            FreeLibrary(winmm_);
            winmm_ = nullptr;
        }
    }

    MenuSoundPlayer(const MenuSoundPlayer&) = delete;
    MenuSoundPlayer& operator=(const MenuSoundPlayer&) = delete;

    void play(MenuSoundEvent ev) const noexcept {
        if (!play_sound_) {
            return;
        }
        const std::vector<std::uint8_t>* buf = nullptr;
        switch (ev) {
            case MenuSoundEvent::Open:       buf = &wav_open_; break;
            case MenuSoundEvent::Close:      buf = &wav_close_; break;
            case MenuSoundEvent::Navigate:   buf = &wav_nav_; break;
            case MenuSoundEvent::Select:     buf = &wav_select_; break;
            case MenuSoundEvent::Back:       buf = &wav_back_; break;
            case MenuSoundEvent::ToggleOn:   buf = &wav_toggle_on_; break;
            case MenuSoundEvent::ToggleOff:  buf = &wav_toggle_off_; break;
            case MenuSoundEvent::SliderStep: buf = &wav_slider_; break;
            case MenuSoundEvent::Favorite:   buf = &wav_favorite_; break;
            default:                         return;
        }
        if (buf && !buf->empty()) {
            (void)play_sound_(reinterpret_cast<LPCWSTR>(buf->data()), nullptr,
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
        write_u16(20u, 1u); // PCM
        write_u16(22u, 1u); // Mono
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

bool is_process_foreground() noexcept {
    const HWND fg = GetForegroundWindow();
    if (!fg || !IsWindowVisible(fg) || IsIconic(fg)) {
        return false;
    }
    DWORD fg_pid = 0;
    GetWindowThreadProcessId(fg, &fg_pid);
    return fg_pid != 0u && fg_pid == GetCurrentProcessId();
}

bool is_device_lost_hr(HRESULT hr) noexcept {
    return hr == DXGI_ERROR_DEVICE_REMOVED ||
           hr == DXGI_ERROR_DEVICE_RESET ||
           hr == DXGI_ERROR_DEVICE_HUNG ||
           hr == DXGI_ERROR_DRIVER_INTERNAL_ERROR;
}

void log_overlay_fault(const char* stage, const char* detail, DWORD seh_code = 0u) noexcept {
    char buf[256]{};
    if (seh_code != 0u) {
        std::snprintf(buf, sizeof(buf),
                      "[vise-menu] overlay fault in %s (SEH 0x%08lX): %s\n",
                      stage ? stage : "unknown",
                      static_cast<unsigned long>(seh_code),
                      detail ? detail : "");
    } else {
        std::snprintf(buf, sizeof(buf),
                      "[vise-menu] overlay exception in %s: %s\n",
                      stage ? stage : "unknown",
                      detail ? detail : "unknown");
    }
    OutputDebugStringA(buf);
}

// Plain non-unwinding SEH trampoline compatible with MSVC /EHsc /W4 /WX.
bool invoke_seh_guarded(void (*fn)(void*) noexcept, void* ctx, DWORD& out_seh_code) noexcept {
    out_seh_code = 0u;
#ifdef _MSC_VER
    __try {
        fn(ctx);
        return true;
    } __except (EXCEPTION_EXECUTE_HANDLER) {
        out_seh_code = GetExceptionCode();
        return false;
    }
#else
    fn(ctx);
    return true;
#endif
}

template <typename Fn>
bool run_guarded_phase(const char* stage, Fn&& fn) noexcept {
    struct State {
        Fn* fn_ptr;
        bool cpp_failed = false;
        char err_msg[160]{};
    };
    State st{&fn};
    auto trampoline = [](void* raw) noexcept {
        auto* s = static_cast<State*>(raw);
        try {
            (*s->fn_ptr)();
        } catch (const std::exception& e) {
            s->cpp_failed = true;
            std::snprintf(s->err_msg, sizeof(s->err_msg), "%s", e.what() ? e.what() : "std::exception");
        } catch (...) {
            s->cpp_failed = true;
            std::snprintf(s->err_msg, sizeof(s->err_msg), "unknown C++ exception");
        }
    };
    DWORD seh_code = 0u;
    if (!invoke_seh_guarded(trampoline, &st, seh_code)) {
        log_overlay_fault(stage, "hardware/SEH exception caught; recovering", seh_code);
        return false;
    }
    if (st.cpp_failed) {
        log_overlay_fault(stage, st.err_msg, 0u);
        return false;
    }
    return true;
}

template <typename Fn>
void run_noexcept_action(const char* stage, Fn&& fn) noexcept {
    try {
        fn();
    } catch (const std::exception& e) {
        log_overlay_fault(stage, e.what(), 0u);
    } catch (...) {
        log_overlay_fault(stage, "unknown exception", 0u);
    }
}

struct InputPoller {
    MenuToggleKeys toggle{};
    RepeatButtonState up{};
    RepeatButtonState down{};
    RepeatButtonState page_up{};
    RepeatButtonState page_down{};
    RepeatButtonState home{};
    RepeatButtonState end{};
    RepeatButtonState left{};
    RepeatButtonState right{};
    RepeatButtonState select{};
    RepeatButtonState back{};
    RepeatButtonState secondary{};
    RepeatButtonState filter_activate{};
    RepeatButtonState filter_esc{};
    RepeatButtonState filter_bs{};
    RepeatButtonState filter_paste{};
    std::array<RepeatButtonState, 256> filter_keys{};
    GamepadNavPoller gamepad{};
    bool last_input_was_gamepad = false;

    void reset_all() noexcept {
        toggle.reset();
        reset_kbd_nav();
        gamepad.reset_all();
    }

    void reset_filter_keys() noexcept {
        filter_bs.reset();
        filter_paste.reset();
        for (auto& k : filter_keys) {
            k.reset();
        }
    }

    void reset_kbd_nav() noexcept {
        up.reset();
        down.reset();
        page_up.reset();
        page_down.reset();
        home.reset();
        end.reset();
        left.reset();
        right.reset();
        select.reset();
        back.reset();
        secondary.reset();
        filter_activate.reset();
        filter_esc.reset();
        reset_filter_keys();
    }

    static bool vk_down(int vk) noexcept {
        if (vk <= 0 || vk > 255) {
            return false;
        }
        return (GetAsyncKeyState(vk) & 0x8000) != 0;
    }

    static std::string vk_to_filter_utf8(int vk, bool shift, bool altgr) {
        if (vk >= VK_NUMPAD0 && vk <= VK_NUMPAD9) {
            return std::string(1u, static_cast<char>('0' + (vk - VK_NUMPAD0)));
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
        wchar_t buf[8]{};
        const UINT scan = MapVirtualKeyW(static_cast<UINT>(vk), MAPVK_VK_TO_VSC);
        const int n = ToUnicode(static_cast<UINT>(vk), scan, key_state, buf, 8, 0x04u);
        if (n > 0) {
            const int utf8_len = WideCharToMultiByte(CP_UTF8, 0, buf, n, nullptr, 0, nullptr, nullptr);
            if (utf8_len > 0) {
                std::string out(static_cast<std::size_t>(utf8_len), '\0');
                if (WideCharToMultiByte(CP_UTF8, 0, buf, n, out.data(), utf8_len, nullptr, nullptr) == utf8_len) {
                    return out;
                }
            }
        }
        if (n < 0) {
            return {};
        }
        const char fallback = altgr ? '\0' : fallback_filter_char_us(vk, shift);
        return fallback != '\0' ? std::string(1u, fallback) : std::string{};
    }

    void tick(MenuUi* ui,
              XInputDynamic& xinput,
              std::int64_t now_ms) {
        if (!ui) {
            return;
        }

        xinput.tick_haptics(now_ms);

        if (!is_process_foreground()) {
            reset_all();
            xinput.stop_vibration();
            return;
        }

        const MenuSettings cfg = ui->settings();
        const auto toggle_keys = menu_toggle_keys(cfg.toggle_vk);
        const bool alt_down = vk_down(VK_MENU);
        if (toggle.poll(toggle_keys[0], toggle_keys[1], alt_down, &vk_down)) {
            last_input_was_gamepad = false;
            ui->toggle_open();
        }

        // Merge dynamic SDL3 (DualSense/DualShock/Switch) with XInput (Xbox).
        GamepadSnapshot pad_snap{};
        const bool pad_connected = xinput.poll_snapshot(now_ms, pad_snap);
        ui->set_active_gamepad(pad_snap.kind, pad_snap.backend, pad_snap.device_name);

        if (cfg.gamepad_enabled && pad_connected) {
            const GamepadNavActions pad = gamepad.poll_snapshot(
                pad_snap, ui->is_open(), cfg.gamepad_enabled, cfg.gamepad_combo, now_ms);
            if (pad.any()) {
                last_input_was_gamepad = true;
            }
            if (pad.toggle) {
                ui->toggle_open();
            } else if (ui->is_open()) {
                if (pad.up)        run_noexcept_action("pad.up", [&]() { ui->nav_up(); });
                if (pad.down)      run_noexcept_action("pad.down", [&]() { ui->nav_down(); });
                if (pad.page_up)   run_noexcept_action("pad.page_up", [&]() { ui->nav_page_up(); });
                if (pad.page_down) run_noexcept_action("pad.page_down", [&]() { ui->nav_page_down(); });
                if (pad.left)      run_noexcept_action("pad.left", [&]() { ui->nav_left(); });
                if (pad.right)     run_noexcept_action("pad.right", [&]() { ui->nav_right(); });
                if (pad.select)    run_noexcept_action("pad.select", [&]() { ui->nav_select(); });
                if (pad.back)      run_noexcept_action("pad.back", [&]() { ui->nav_back(); });
                if (pad.secondary) run_noexcept_action("pad.secondary", [&]() { ui->nav_secondary(); });
            }
        } else {
            gamepad.reset_all();
        }

        if (!ui->is_open()) {
            reset_kbd_nav();
            return;
        }

        // Activate interactive catalog search via '/' or Ctrl+F on searchable pages.
        const bool shift_held = vk_down(VK_SHIFT);
        const bool ctrl_held = vk_down(VK_CONTROL);
        const bool slash_chord = (vk_down(VK_OEM_2) && !shift_held && !ctrl_held) || vk_down(VK_DIVIDE);
        const bool ctrl_f_chord = ctrl_held && vk_down('F');
        const bool activate_down = slash_chord || ctrl_f_chord;
        if (filter_activate.poll(activate_down, now_ms, false)) {
            if (ui->is_page_searchable() && !ui->is_filter_active()) {
                last_input_was_gamepad = false;
                run_noexcept_action("kbd.begin_filter", [&]() { ui->begin_filter(); });
                reset_filter_keys();
                // Pre-arm activating keys so '/' or 'f' isn't typed immediately into the filter.
                if (ctrl_f_chord) {
                    filter_keys[static_cast<std::size_t>('F')].arm_held(now_ms);
                }
                if (vk_down(VK_OEM_2)) {
                    filter_keys[static_cast<std::size_t>(VK_OEM_2)].arm_held(now_ms);
                }
                if (vk_down(VK_DIVIDE)) {
                    filter_keys[static_cast<std::size_t>(VK_DIVIDE)].arm_held(now_ms);
                }
                return;
            }
        }

        // Escape clears an active filter or non-empty filter query without closing the menu.
        if (filter_esc.poll(vk_down(VK_ESCAPE), now_ms, false)) {
            if (ui->is_filter_active() || !ui->filter_text().empty()) {
                last_input_was_gamepad = false;
                run_noexcept_action("kbd.clear_filter", [&]() { ui->clear_filter(); });
                reset_filter_keys();
                return;
            }
        }

        if (ui->is_filter_active()) {
            if (up.poll(vk_down(VK_UP), now_ms, true)) {
                last_input_was_gamepad = false;
                run_noexcept_action("kbd.filter_up", [&]() { ui->nav_up(); });
            }
            if (down.poll(vk_down(VK_DOWN), now_ms, true)) {
                last_input_was_gamepad = false;
                run_noexcept_action("kbd.filter_down", [&]() { ui->nav_down(); });
            }
            if (page_up.poll(vk_down(VK_PRIOR), now_ms, true)) {
                last_input_was_gamepad = false;
                run_noexcept_action("kbd.filter_page_up", [&]() { ui->nav_page_up(); });
            }
            if (page_down.poll(vk_down(VK_NEXT), now_ms, true)) {
                last_input_was_gamepad = false;
                run_noexcept_action("kbd.filter_page_down", [&]() { ui->nav_page_down(); });
            }
            if (select.poll(vk_down(VK_RETURN), now_ms, false)) {
                last_input_was_gamepad = false;
                run_noexcept_action("kbd.filter_select", [&]() { ui->nav_select(); });
            }
            if (filter_bs.poll(vk_down(VK_BACK), now_ms, true)) {
                last_input_was_gamepad = false;
                run_noexcept_action("kbd.filter_bs", [&]() { ui->filter_backspace(); });
            }
            const bool altgr_held = vk_down(VK_RMENU) && vk_down(VK_LCONTROL);
            const bool paste_chord = (ctrl_held && !altgr_held && vk_down('V')) ||
                                     (shift_held && !ctrl_held && !altgr_held && vk_down(VK_INSERT));
            if (filter_paste.poll(paste_chord, now_ms, false)) {
                if (vk_down('V')) {
                    filter_keys[static_cast<std::size_t>('V')].arm_held(now_ms);
                }
                if (OpenClipboard(nullptr)) {
                    std::string pasted;
                    if (HANDLE h = GetClipboardData(CF_UNICODETEXT)) {
                        if (const auto* wtext = static_cast<const wchar_t*>(GlobalLock(h))) {
                            const int len = WideCharToMultiByte(CP_UTF8, 0, wtext, -1, nullptr, 0, nullptr, nullptr);
                            if (len > 1) {
                                std::string raw(static_cast<std::size_t>(len - 1), '\0');
                                WideCharToMultiByte(CP_UTF8, 0, wtext, -1, raw.data(), len - 1, nullptr, nullptr);
                                for (char ch : raw) {
                                    if (ch == '\r' || ch == '\n') break;
                                    pasted.push_back(ch == '\t' ? ' ' : ch);
                                }
                                while (!pasted.empty() && pasted.front() == ' ') pasted.erase(pasted.begin());
                                while (!pasted.empty() && pasted.back() == ' ') pasted.pop_back();
                            }
                            GlobalUnlock(h);
                        }
                    }
                    CloseClipboard();
                    if (!pasted.empty()) {
                        last_input_was_gamepad = false;
                        run_noexcept_action("kbd.filter_paste", [&]() { ui->filter_push_utf8(pasted); });
                    }
                }
            }
            if (!ctrl_held || altgr_held) {
                for (int vk : kPrintableFilterVks) {
                    if (filter_keys[static_cast<std::size_t>(vk)].poll(vk_down(vk), now_ms, true)) {
                        const std::string utf8 = vk_to_filter_utf8(vk, shift_held, altgr_held);
                        if (!utf8.empty()) {
                            last_input_was_gamepad = false;
                            run_noexcept_action("kbd.filter_char", [&]() { ui->filter_push_utf8(utf8); });
                        }
                    }
                }
            }
            return;
        }

        reset_filter_keys();

        if (up.poll(vk_down(VK_UP) || vk_down(VK_NUMPAD8), now_ms, true)) {
            last_input_was_gamepad = false;
            run_noexcept_action("kbd.up", [&]() { ui->nav_up(); });
        }
        if (down.poll(vk_down(VK_DOWN) || vk_down(VK_NUMPAD2), now_ms, true)) {
            last_input_was_gamepad = false;
            run_noexcept_action("kbd.down", [&]() { ui->nav_down(); });
        }
        if (page_up.poll(vk_down(VK_PRIOR), now_ms, true)) {
            last_input_was_gamepad = false;
            run_noexcept_action("kbd.page_up", [&]() { ui->nav_page_up(); });
        }
        if (page_down.poll(vk_down(VK_NEXT), now_ms, true)) {
            last_input_was_gamepad = false;
            run_noexcept_action("kbd.page_down", [&]() { ui->nav_page_down(); });
        }
        if (home.poll(menu_home_key_is_free(cfg.toggle_vk) && vk_down(VK_HOME), now_ms, false)) {
            last_input_was_gamepad = false;
            run_noexcept_action("kbd.home", [&]() { ui->nav_home(); });
        }
        if (end.poll(vk_down(VK_END), now_ms, false)) {
            last_input_was_gamepad = false;
            run_noexcept_action("kbd.end", [&]() { ui->nav_end(); });
        }
        if (left.poll(vk_down(VK_LEFT) || vk_down(VK_NUMPAD4), now_ms, true)) {
            last_input_was_gamepad = false;
            run_noexcept_action("kbd.left", [&]() { ui->nav_left(); });
        }
        if (right.poll(vk_down(VK_RIGHT) || vk_down(VK_NUMPAD6), now_ms, true)) {
            last_input_was_gamepad = false;
            run_noexcept_action("kbd.right", [&]() { ui->nav_right(); });
        }
        if (select.poll(vk_down(VK_RETURN) || vk_down(VK_NUMPAD5), now_ms, false)) {
            last_input_was_gamepad = false;
            run_noexcept_action("kbd.select", [&]() { ui->nav_select(); });
        }
        if (back.poll(vk_down(VK_BACK) || vk_down(VK_NUMPAD0), now_ms, false)) {
            last_input_was_gamepad = false;
            run_noexcept_action("kbd.back", [&]() { ui->nav_back(); });
        }
        if (secondary.poll(vk_down(VK_F7) || vk_down(VK_MULTIPLY), now_ms, false)) {
            last_input_was_gamepad = false;
            run_noexcept_action("kbd.secondary", [&]() { ui->nav_secondary(); });
        }
    }
};

struct EnumGameWindowCtx {
    DWORD pid = 0;
    HWND overlay_hwnd = nullptr;
    HWND best_unowned = nullptr;
    std::int64_t best_unowned_area = 0;
    HWND best_any = nullptr;
    std::int64_t best_any_area = 0;
};

BOOL CALLBACK enum_game_windows_proc(HWND hwnd, LPARAM lparam) {
    auto* ctx = reinterpret_cast<EnumGameWindowCtx*>(lparam);
    if (!ctx || hwnd == ctx->overlay_hwnd) {
        return TRUE;
    }
    if (!IsWindowVisible(hwnd) || IsIconic(hwnd)) {
        return TRUE;
    }

    DWORD pid = 0;
    GetWindowThreadProcessId(hwnd, &pid);
    if (pid == 0u || pid != ctx->pid) {
        return TRUE;
    }

    const LONG_PTR style = GetWindowLongPtrW(hwnd, GWL_STYLE);
    if ((style & WS_CHILD) != 0) {
        return TRUE;
    }

    // Reject tool, layered, transparent, or non-activating helper/overlay windows
    // (e.g. ReVIctory/Vesper helper windows or other in-process overlays).
    // A real game window can use WS_EX_NOREDIRECTIONBITMAP for composition.
    const LONG_PTR ex_style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
    constexpr LONG_PTR kExcludedExStyles =
        WS_EX_TOOLWINDOW | WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_NOACTIVATE;
    if ((ex_style & kExcludedExStyles) != 0) {
        return TRUE;
    }

    // Ignore DWM-cloaked windows that still report IsWindowVisible() == TRUE.
    DWORD cloaked = 0;
    if (SUCCEEDED(DwmGetWindowAttribute(hwnd, DWMWA_CLOAKED, &cloaked, sizeof(cloaked))) &&
        cloaked != 0u) {
        return TRUE;
    }

    wchar_t class_name[128]{};
    if (GetClassNameW(hwnd, class_name, static_cast<int>(sizeof(class_name) / sizeof(class_name[0]))) > 0) {
        if (std::wcscmp(class_name, kOverlayClassName) == 0) {
            return TRUE;
        }
    }

    RECT rc{};
    if (!GetClientRect(hwnd, &rc)) {
        return TRUE;
    }
    const std::int64_t w = static_cast<std::int64_t>(rc.right - rc.left);
    const std::int64_t h = static_cast<std::int64_t>(rc.bottom - rc.top);
    if (w < kMinGameWindowWidth || h < kMinGameWindowHeight ||
        w > D3D11_REQ_TEXTURE2D_U_OR_V_DIMENSION || h > D3D11_REQ_TEXTURE2D_U_OR_V_DIMENSION) {
        return TRUE;
    }
    const std::int64_t area = w * h;

    if (area > ctx->best_any_area) {
        ctx->best_any = hwnd;
        ctx->best_any_area = area;
    }
    if (GetWindow(hwnd, GW_OWNER) == nullptr && area > ctx->best_unowned_area) {
        ctx->best_unowned = hwnd;
        ctx->best_unowned_area = area;
    }
    return TRUE;
}

HWND find_game_window(HWND overlay_hwnd) noexcept {
    EnumGameWindowCtx ctx{};
    ctx.pid = GetCurrentProcessId();
    ctx.overlay_hwnd = overlay_hwnd;
    EnumWindows(enum_game_windows_proc, reinterpret_cast<LPARAM>(&ctx));
    return ctx.best_unowned ? ctx.best_unowned : ctx.best_any;
}

bool is_running_under_wine() noexcept {
    HMODULE ntdll = GetModuleHandleW(L"ntdll.dll");
    return ntdll != nullptr && GetProcAddress(ntdll, "wine_get_version") != nullptr;
}

// Enables Per-Monitor DPI Awareness strictly on the overlay thread (never mutates
// the game process's global DPI mode) so GetClientRect/ClientToScreen/SetWindowPos
// operate in physical pixels on high-DPI and mixed-DPI multi-monitor setups.
void enable_thread_per_monitor_dpi_awareness() noexcept {
    HMODULE user32 = GetModuleHandleW(L"user32.dll");
    if (!user32) {
        return;
    }
    using SetThreadDpiAwarenessContextFn = DPI_AWARENESS_CONTEXT(WINAPI*)(DPI_AWARENESS_CONTEXT);
    auto set_ctx = reinterpret_cast<SetThreadDpiAwarenessContextFn>(
        GetProcAddress(user32, "SetThreadDpiAwarenessContext"));
    if (!set_ctx) {
        return;
    }
    if (set_ctx(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) == nullptr) {
        (void)set_ctx(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE);
    }
}

bool get_client_screen_rect(HWND hwnd, RECT& out_rect) noexcept {
    RECT client{};
    if (GetClientRect(hwnd, &client)) {
        POINT tl{client.left, client.top};
        POINT br{client.right, client.bottom};
        if (ClientToScreen(hwnd, &tl) && ClientToScreen(hwnd, &br) &&
            br.x > tl.x && br.y > tl.y) {
            out_rect.left = tl.x;
            out_rect.top = tl.y;
            out_rect.right = br.x;
            out_rect.bottom = br.y;
            return true;
        }
    }
    // Fallback for borderless Wine/Proton or Gamescope surfaces where ClientToScreen
    // may return degenerate extents.
    RECT win_rc{};
    if (GetWindowRect(hwnd, &win_rc) &&
        win_rc.right > win_rc.left && win_rc.bottom > win_rc.top) {
        out_rect = win_rc;
        return true;
    }
    return false;
}

void clamp_rect_to_target_monitor(HWND target_hwnd, const RECT& target_rect, RECT& io_rect) noexcept {
    RECT bounds = target_rect;
    if (HMONITOR mon = MonitorFromWindow(target_hwnd, MONITOR_DEFAULTTONEAREST)) {
        MONITORINFO mi{};
        mi.cbSize = sizeof(mi);
        if (GetMonitorInfoW(mon, &mi)) {
            bounds.left = std::max(bounds.left, mi.rcMonitor.left);
            bounds.top = std::max(bounds.top, mi.rcMonitor.top);
            bounds.right = std::min(bounds.right, mi.rcMonitor.right);
            bounds.bottom = std::min(bounds.bottom, mi.rcMonitor.bottom);
        }
    }
    if (bounds.right <= bounds.left + 16 || bounds.bottom <= bounds.top + 16) {
        bounds = target_rect;
    }
    const LONG w = std::max<LONG>(16, std::min<LONG>(io_rect.right - io_rect.left, bounds.right - bounds.left));
    const LONG h = std::max<LONG>(16, std::min<LONG>(io_rect.bottom - io_rect.top, bounds.bottom - bounds.top));
    io_rect.left = std::clamp(io_rect.left, bounds.left, std::max(bounds.left, bounds.right - w));
    io_rect.top = std::clamp(io_rect.top, bounds.top, std::max(bounds.top, bounds.bottom - h));
    io_rect.right = io_rect.left + w;
    io_rect.bottom = io_rect.top + h;
}

bool overlay_window_alive(HWND hwnd) noexcept {
    return hwnd != nullptr && IsWindow(hwnd) != FALSE;
}

HWND overlay_owner_hwnd(HWND overlay) noexcept {
    if (!overlay_window_alive(overlay)) {
        return nullptr;
    }
    return reinterpret_cast<HWND>(GetWindowLongPtrW(overlay, GWLP_HWNDPARENT));
}

// Minimized, destroyed, or the overlay itself is not a usable owner. An owned
// popup is hidden while its owner is iconic, and it is destroyed with the owner.
HWND desired_overlay_owner(HWND overlay, HWND game) noexcept {
    if (!overlay_window_alive(game) || game == overlay || IsIconic(game)) {
        return nullptr;
    }
    return game;
}

void bind_overlay_owner(HWND overlay, HWND game) noexcept {
    if (!overlay_window_alive(overlay)) {
        return;
    }
    const HWND desired = desired_overlay_owner(overlay, game);
    if (overlay_owner_hwnd(overlay) == desired) {
        return;
    }
    SetWindowLongPtrW(overlay, GWLP_HWNDPARENT, reinterpret_cast<LONG_PTR>(desired));
}

bool game_window_looks_exclusive_fullscreen(HWND game) noexcept {
    if (!overlay_window_alive(game) || IsIconic(game)) {
        return false;
    }
    RECT window_rect{};
    if (!GetWindowRect(game, &window_rect)) {
        return false;
    }
    const HMONITOR monitor = MonitorFromWindow(game, MONITOR_DEFAULTTONEAREST);
    if (monitor == nullptr) {
        return false;
    }
    MONITORINFO info{};
    info.cbSize = sizeof(info);
    if (!GetMonitorInfoW(monitor, &info)) {
        return false;
    }
    constexpr LONG slop = 2;
    const RECT& monitor_rect = info.rcMonitor;
    if (window_rect.left > monitor_rect.left + slop ||
        window_rect.top > monitor_rect.top + slop ||
        window_rect.right < monitor_rect.right - slop ||
        window_rect.bottom < monitor_rect.bottom - slop) {
        return false;
    }
    const LONG_PTR style = GetWindowLongPtrW(game, GWL_STYLE);
    return (style & (WS_CAPTION | WS_THICKFRAME)) == 0;
}

// GW_HWNDPREV is the window above us. The game, or any non-topmost window,
// means the overlay has been buried.
bool overlay_z_order_stale(HWND overlay, HWND game) noexcept {
    if (!overlay_window_alive(overlay)) {
        return false;
    }
    const HWND previous = GetWindow(overlay, GW_HWNDPREV);
    if (previous == nullptr) {
        return false;
    }
    if (previous == game) {
        return true;
    }
    if (!overlay_window_alive(previous)) {
        return false;
    }
    return (GetWindowLongPtrW(previous, GWL_EXSTYLE) & WS_EX_TOPMOST) == 0;
}

UINT overlay_pos_flags(HWND overlay, UINT extra) noexcept {
    UINT flags = SWP_NOACTIVATE | SWP_NOSENDCHANGING | extra;
    if (!overlay_window_alive(overlay_owner_hwnd(overlay))) {
        flags |= SWP_NOOWNERZORDER;
    }
    return flags;
}

HWND overlay_insert_after(bool wine_runtime, bool game_foreground, HWND game) noexcept {
    if (wine_runtime || game_foreground) {
        return HWND_TOPMOST;
    }
    return game;
}

void sync_overlay_topmost_style(HWND overlay, bool want_topmost) noexcept {
    if (!overlay_window_alive(overlay)) {
        return;
    }
    const LONG_PTR ex = GetWindowLongPtrW(overlay, GWL_EXSTYLE);
    if (want_topmost) {
        if ((ex & WS_EX_TOPMOST) == 0) {
            SetWindowLongPtrW(overlay, GWL_EXSTYLE, ex | WS_EX_TOPMOST);
        }
    } else if ((ex & WS_EX_TOPMOST) != 0) {
        SetWindowLongPtrW(overlay, GWL_EXSTYLE, ex & ~static_cast<LONG_PTR>(WS_EX_TOPMOST));
    }
}

// Raise only when asked. Wine keeps TOPMOST for the whole time the overlay is
// shown so a Wayland compositor does not bury the unowned popup. On Windows,
// drop TOPMOST while the game is not the foreground app.
void raise_overlay_above_game(HWND overlay, HWND game, bool wine_runtime,
                              bool game_foreground, bool show) noexcept {
    if (!overlay_window_alive(overlay) || !overlay_window_alive(game)) {
        return;
    }
    const bool want_topmost = wine_runtime || game_foreground;
    sync_overlay_topmost_style(overlay, want_topmost);
    const UINT extra = SWP_NOMOVE | SWP_NOSIZE | (show ? SWP_SHOWWINDOW : 0u);
    SetWindowPos(overlay, overlay_insert_after(wine_runtime, game_foreground, game),
                 0, 0, 0, 0, overlay_pos_flags(overlay, extra));
}

// Verifies and enforces mandatory click-through extended window styles so mouse
// input to the game window is NEVER intercepted. TOPMOST is adjusted when the
// overlay is shown, focus or owner changes, or z-order has gone stale.
void ensure_click_through_styles(HWND hwnd, bool use_noredirection_bitmap) noexcept {
    if (!hwnd || !IsWindow(hwnd)) {
        return;
    }
    constexpr LONG_PTR kRequiredExStyles =
        WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW;
    const LONG_PTR cur = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
    if ((cur & kRequiredExStyles) != kRequiredExStyles) {
        SetWindowLongPtrW(hwnd, GWL_EXSTYLE, cur | kRequiredExStyles);
        const BYTE alpha = use_noredirection_bitmap ? 255u : 244u;
        (void)SetLayeredWindowAttributes(hwnd, 0, alpha, LWA_ALPHA);
    }
}

bool file_exists_ansi(const char* path) noexcept {
    if (!path || path[0] == '\0') {
        return false;
    }
    const DWORD attrs = GetFileAttributesA(path);
    return (attrs != INVALID_FILE_ATTRIBUTES) && ((attrs & FILE_ATTRIBUTE_DIRECTORY) == 0);
}

ImFont* load_first_font(ImGuiIO& io, const char* const* candidates, std::size_t count, float size_px,
                        float density) {
    static_assert(std::is_same_v<ImWchar, std::uint16_t>);

    ImFontConfig cfg{};
    cfg.OversampleH = density < 2.0f ? 2 : 1;
    cfg.OversampleV = 1;
    // Snapping rounds advances to whole units of size_px: uneven spacing at high density.
    cfg.PixelSnapH = density < 1.5f;
    cfg.RasterizerDensity = density;

    for (std::size_t i = 0; i < count; ++i) {
        if (file_exists_ansi(candidates[i])) {
            if (ImFont* f = io.Fonts->AddFontFromFileTTF(candidates[i], size_px, &cfg, kOverlayPrimaryRanges)) {
                return f;
            }
        }
    }
    return nullptr;
}

// Banner wordmark only. Rasterize at the size draw_vise_banner actually paints
// (up to ~75px) so VISE is not a 30px atlas scaled up on 1080p/1440p/4K.
ImFont* load_title_font(ImGuiIO& io, const char* const* candidates, std::size_t count, float size_px,
                        float density) {
    static constexpr ImWchar kTitleAsciiRanges[] = {
        0x0020, 0x007E,
        0,
    };

    ImFontConfig cfg{};
    cfg.OversampleH = density < 2.0f ? 2 : 1;
    cfg.OversampleV = density < 2.0f ? 2 : 1;
    cfg.PixelSnapH = false;
    cfg.RasterizerDensity = density;

    for (std::size_t i = 0; i < count; ++i) {
        if (file_exists_ansi(candidates[i])) {
            if (ImFont* f = io.Fonts->AddFontFromFileTTF(candidates[i], size_px, &cfg, kTitleAsciiRanges)) {
                return f;
            }
        }
    }
    return nullptr;
}

void merge_cjk_fallback_font(ImGuiIO& io,
                             const char* const* candidates,
                             std::size_t count,
                             float size_px,
                             float density,
                             const ImWchar* glyph_ranges) {
    if (!glyph_ranges || glyph_ranges[0] == 0) {
        return;
    }
    ImFontConfig cfg{};
    cfg.MergeMode = true;
    // OversampleH = 1 prevents dropped thin Hanzi strokes in high-density CJK atlases.
    cfg.OversampleH = 1;
    cfg.OversampleV = 1;
    cfg.PixelSnapH = density < 1.5f;
    cfg.RasterizerDensity = density;

    for (std::size_t i = 0; i < count; ++i) {
        if (file_exists_ansi(candidates[i])) {
            if (io.Fonts->AddFontFromFileTTF(candidates[i], size_px, &cfg, glyph_ranges) != nullptr) {
                return;
            }
        }
    }
}

void build_d3d11_overlay_fonts(ImGuiIO& io,
                               float density,
                               bool include_full_cjk,
                               ImVector<ImWchar>& cjk_ranges,
                               ImFont*& body_font,
                               ImFont*& bold_font,
                               ImFont*& title_font) {
    io.Fonts->Clear();
    io.Fonts->Flags |= ImFontAtlasFlags_NoPowerOfTwoHeight;
    io.Fonts->TexDesiredWidth = include_full_cjk || density > 1.5f ? 4096 : 2048;

    static constexpr const char* kBodyFonts[] = {
        "C:\\Windows\\Fonts\\segoeui.ttf",
        "C:\\Windows\\Fonts\\arial.ttf",
    };
    static constexpr const char* kBoldFonts[] = {
        "C:\\Windows\\Fonts\\segoeuib.ttf",
        "C:\\Windows\\Fonts\\arialbd.ttf",
    };
    static constexpr const char* kTitleFonts[] = {
        "C:\\Windows\\Fonts\\georgiaz.ttf",
        "C:\\Windows\\Fonts\\georgiab.ttf",
        "C:\\Windows\\Fonts\\timesbi.ttf",
    };
    static constexpr const char* kKoreanBodyFonts[] = {
        "C:\\Windows\\Fonts\\malgun.ttf",
    };
    static constexpr const char* kKoreanBoldFonts[] = {
        "C:\\Windows\\Fonts\\malgunbd.ttf",
        "C:\\Windows\\Fonts\\malgun.ttf",
    };
    static constexpr const char* kCjkBodyFonts[] = {
        "C:\\Windows\\Fonts\\msyh.ttc",
        "C:\\Windows\\Fonts\\msyh.ttf",
        "C:\\Windows\\Fonts\\simhei.ttf",
        "C:\\Windows\\Fonts\\simsun.ttc",
    };
    static constexpr const char* kCjkBoldFonts[] = {
        "C:\\Windows\\Fonts\\msyhbd.ttc",
        "C:\\Windows\\Fonts\\msyhbd.ttf",
        "C:\\Windows\\Fonts\\msyh.ttc",
        "C:\\Windows\\Fonts\\simhei.ttf",
    };

    // Build exact fallback glyph range for codepoints not already covered by the primary
    // Latin/Latin-Extended/Cyrillic font (so Segoe UI renders es/pt-BR/de/fr/ru/vi natively,
    // while YaHei merges cleanly for CJK and other scripts).
    cjk_ranges.clear();
    ImFontGlyphRangesBuilder builder;
    bool has_hangul = false;
    const std::string corpus = global_menu_i18n().collect_active_utf8_corpus();
    if (!corpus.empty()) {
        std::size_t cpos = 0u;
        std::uint32_t cp = 0u;
        while (decode_utf8_codepoint(corpus, cpos, cp)) {
            if (!in_overlay_primary_ranges(cp) && cp > 0x007Fu && cp <= 0xFFFFu) {
                builder.AddChar(static_cast<ImWchar>(cp));
                if (cp >= 0xAC00u && cp <= 0xD7A3u) {
                    has_hangul = true;
                }
            }
        }
    }
    if (include_full_cjk) {
        static constexpr ImWchar kCjkPunctRanges[] = {
            0x3000, 0x303F, // CJK Symbols and Punctuation
            0xFF00, 0xFFEF, // Halfwidth and Fullwidth Forms
            0,
        };
        builder.AddRanges(io.Fonts->GetGlyphRangesChineseSimplifiedCommon());
        builder.AddRanges(kCjkPunctRanges);
    }
    builder.BuildRanges(&cjk_ranges);
    const ImWchar* ranges_ptr = cjk_ranges.empty() ? nullptr : cjk_ranges.Data;

    body_font = load_first_font(io, kBodyFonts, 2, kMenuFontPx, density);
    if (!body_font) {
        body_font = io.Fonts->AddFontDefault();
    }
    if (body_font && ranges_ptr) {
        merge_cjk_fallback_font(io, kCjkBodyFonts, 4, 17.5f, density, ranges_ptr);
        if (has_hangul) {
            merge_cjk_fallback_font(io, kKoreanBodyFonts, 1, 17.5f, density, ranges_ptr);
        }
    }

    bold_font = load_first_font(io, kBoldFonts, 2, kMenuFontPx, density);
    if (bold_font && ranges_ptr) {
        merge_cjk_fallback_font(io, kCjkBoldFonts, 4, 17.5f, density, ranges_ptr);
        if (has_hangul) {
            merge_cjk_fallback_font(io, kKoreanBoldFonts, 2, 17.5f, density, ranges_ptr);
        }
    } else if (!bold_font) {
        bold_font = body_font;
    }

    title_font = load_title_font(io, kTitleFonts, 3, 72.0f, density);
    if (!title_font) {
        title_font = bold_font;
    }

    (void)io.Fonts->Build();
}

LRESULT CALLBACK overlay_wnd_proc(HWND hwnd, UINT msg, WPARAM wparam, LPARAM lparam) {
    switch (msg) {
        case WM_NCHITTEST:
            return HTTRANSPARENT;
        case WM_MOUSEACTIVATE:
            return MA_NOACTIVATE;
        case WM_ERASEBKGND:
            return 1;
        case WM_DPICHANGED:
            // Overlay geometry tracks the game window's physical client rect directly.
            return 0;
        case WM_CLOSE:
            // The overlay window is replaceable. Only stop() ends the worker;
            // discard this HWND after releasing its graphics resources.
            ShowWindow(hwnd, SW_HIDE);
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, 1);
            return 0;
        case WM_DESTROY:
            // thread_main() detects a destroyed HWND and recreates it on demand.
            return 0;
        default:
            return DefWindowProcW(hwnd, msg, wparam, lparam);
    }
}

enum class RenderMode {
    None,
    DirectComposition,
    HwndFallback,
};

using DCompositionCreateDeviceFn = HRESULT(STDAPICALLTYPE*)(IDXGIDevice*, REFIID, void**);
constexpr DXGI_FORMAT kOverlayFormat = DXGI_FORMAT_B8G8R8A8_UNORM;

HWND create_overlay_window(HINSTANCE hinst,
                           bool use_noredirection_bitmap,
                           int x, int y, int w, int h,
                           HWND owner) noexcept {
    // WS_EX_LAYERED | WS_EX_TRANSPARENT is mandatory on Windows 10/11 for cross-thread
    // top-level mouse click-through; WS_EX_TRANSPARENT alone still intercepts mouse input
    // from other threads (breaking native mouse capture such as CNF-Larp).
    // The game HWND is the owner so Win32 and Wine publish WM_TRANSIENT_FOR and the
    // popup stays above an exclusive-fullscreen client. A failed owned create retries
    // unowned. Never destroy the game window.
    DWORD ex_style = static_cast<DWORD>(overlay_window_ex_style(use_noredirection_bitmap));
    HWND parent = nullptr;
    if (owner != nullptr && IsWindow(owner) && !IsIconic(owner)) {
        parent = owner;
    }

    const int width = std::max(w, 16);
    const int height = std::max(h, 16);
    HWND hwnd = CreateWindowExW(
        ex_style,
        kOverlayClassName,
        L"VISE Menu Overlay",
        WS_POPUP,
        x, y, width, height,
        parent,
        nullptr,
        hinst,
        nullptr);
    if (!hwnd && parent != nullptr) {
        hwnd = CreateWindowExW(
            ex_style,
            kOverlayClassName,
            L"VISE Menu Overlay",
            WS_POPUP,
            x, y, width, height,
            nullptr,
            nullptr,
            hinst,
            nullptr);
    }
    if (!hwnd) {
        return nullptr;
    }

    // Ensure the layered window alpha multiplier is active (255 lets DirectComposition's
    // per-pixel premultiplied alpha control blending; 244 gives subtle translucency in
    // HWND-swapchain fallback mode on Wine/DXVK).
    const BYTE alpha = use_noredirection_bitmap ? 255u : 244u;
    (void)SetLayeredWindowAttributes(hwnd, 0, alpha, LWA_ALPHA);
    return hwnd;
}

struct D3D11State {
    RenderMode mode = RenderMode::None;
    ID3D11Device* device = nullptr;
    ID3D11DeviceContext* context = nullptr;
    IDXGISwapChain1* swap_chain = nullptr;
    ID3D11RenderTargetView* rtv = nullptr;
    HMODULE d3d11_sys_mod = nullptr;
    HMODULE dcomp_mod = nullptr;
    IDCompositionDevice* dcomp_device = nullptr;
    IDCompositionTarget* dcomp_target = nullptr;
    IDCompositionVisual* dcomp_visual = nullptr;
    ComPtr<IDCompositionSurface> dcomp_surface;
    ComPtr<ID3D11Texture2D> render_texture;
    ComPtr<ID3D11Device> composition_d3d_device;
    ComPtr<ID3D11DeviceContext> composition_context;
    UINT width = 0;
    UINT height = 0;

    bool create(HINSTANCE hinst,
                HWND& io_hwnd,
                std::atomic<std::uintptr_t>& overlay_hwnd_atom,
                int init_x, int init_y,
                UINT init_w, UINT init_h,
                HWND owner,
                bool allow_composition, HRESULT& composition_hr) {
        release();
        if (init_w == 0 || init_h == 0 ||
            init_w > D3D11_REQ_TEXTURE2D_U_OR_V_DIMENSION ||
            init_h > D3D11_REQ_TEXTURE2D_U_OR_V_DIMENSION) {
            return false;
        }

        const D3D_FEATURE_LEVEL feature_levels[] = {
            D3D_FEATURE_LEVEL_11_0,
            D3D_FEATURE_LEVEL_10_0,
        };
        D3D_FEATURE_LEVEL created_level{};

        // Resolve D3D11CreateDevice from System32 when available so a local
        // d3d11.dll graphics proxy (e.g. ReShade) cannot wrap our separate
        // overlay device if the D3D11 backend is active.
        auto create_d3d11_device = &D3D11CreateDevice;
        if (!d3d11_sys_mod) {
            d3d11_sys_mod = LoadLibraryExW(L"d3d11.dll", nullptr, LOAD_LIBRARY_SEARCH_SYSTEM32);
        }
        if (d3d11_sys_mod) {
            if (auto* sys_create = reinterpret_cast<PFN_D3D11_CREATE_DEVICE>(
                    GetProcAddress(d3d11_sys_mod, "D3D11CreateDevice"))) {
                create_d3d11_device = sys_create;
            }
        }

        constexpr UINT create_flags = D3D11_CREATE_DEVICE_BGRA_SUPPORT;
        HRESULT hr = create_d3d11_device(
            nullptr,
            D3D_DRIVER_TYPE_HARDWARE,
            nullptr,
            create_flags,
            feature_levels,
            static_cast<UINT>(sizeof(feature_levels) / sizeof(feature_levels[0])),
            D3D11_SDK_VERSION,
            &device,
            &created_level,
            &context);

        if (FAILED(hr)) {
            hr = create_d3d11_device(
                nullptr,
                D3D_DRIVER_TYPE_WARP,
                nullptr,
                create_flags,
                feature_levels,
                static_cast<UINT>(sizeof(feature_levels) / sizeof(feature_levels[0])),
                D3D11_SDK_VERSION,
                &device,
                &created_level,
                &context);
        }

        if (FAILED(hr) || !device || !context) {
            release();
            return false;
        }

        auto destroy_hwnd = [&]() {
            if (io_hwnd) {
                overlay_hwnd_atom.store(0, std::memory_order_release);
                if (IsWindow(io_hwnd)) {
                    DestroyWindow(io_hwnd);
                }
                io_hwnd = nullptr;
            }
        };

        if (allow_composition) {
            if (!IsWindow(io_hwnd) || (GetWindowLongPtrW(io_hwnd, GWL_EXSTYLE) & WS_EX_NOREDIRECTIONBITMAP) == 0) {
                destroy_hwnd();
                io_hwnd = create_overlay_window(
                    hinst, true, init_x, init_y, static_cast<int>(init_w), static_cast<int>(init_h),
                    owner);
                overlay_hwnd_atom.store(reinterpret_cast<std::uintptr_t>(io_hwnd), std::memory_order_release);
            }
            composition_hr = E_FAIL;
            if (io_hwnd) {
                (void)run_guarded_phase("composition.create", [&]() {
                    composition_hr = create_composition(io_hwnd, init_w, init_h);
                });
            }
            if (SUCCEEDED(composition_hr)) {
                mode = RenderMode::DirectComposition;
                return true;
            }
            release_rtv();
            release_composition();
        }

        // The compact HWND path works on Wine/DXVK and when native composition fails.
        ComPtr<IDXGIDevice> dxgi_device;
        ComPtr<IDXGIAdapter> dxgi_adapter;
        ComPtr<IDXGIFactory2> dxgi_factory;
        hr = device->QueryInterface(IID_PPV_ARGS(dxgi_device.GetAddressOf()));
        if (SUCCEEDED(hr))
            hr = dxgi_device->GetAdapter(dxgi_adapter.GetAddressOf());
        if (SUCCEEDED(hr))
            hr = dxgi_adapter->GetParent(IID_PPV_ARGS(dxgi_factory.GetAddressOf()));
        if (SUCCEEDED(hr)) {
            if (!IsWindow(io_hwnd) || (GetWindowLongPtrW(io_hwnd, GWL_EXSTYLE) & WS_EX_NOREDIRECTIONBITMAP) != 0) {
                destroy_hwnd();
                io_hwnd = create_overlay_window(
                    hinst, false, init_x, init_y, static_cast<int>(init_w), static_cast<int>(init_h),
                    owner);
                overlay_hwnd_atom.store(reinterpret_cast<std::uintptr_t>(io_hwnd), std::memory_order_release);
            }

            if (io_hwnd) {
                const DXGI_SWAP_EFFECT effects[] = {
                    DXGI_SWAP_EFFECT_DISCARD,
                    DXGI_SWAP_EFFECT_FLIP_DISCARD,
                };
                for (DXGI_SWAP_EFFECT eff : effects) {
                    DXGI_SWAP_CHAIN_DESC1 sd{};
                    sd.Width = init_w;
                    sd.Height = init_h;
                    sd.Format = kOverlayFormat;
                    sd.Stereo = FALSE;
                    sd.SampleDesc.Count = 1;
                    sd.SampleDesc.Quality = 0;
                    sd.BufferUsage = DXGI_USAGE_RENDER_TARGET_OUTPUT;
                    sd.BufferCount = (eff == DXGI_SWAP_EFFECT_FLIP_DISCARD) ? 2u : 1u;
                    sd.Scaling = DXGI_SCALING_STRETCH;
                    sd.SwapEffect = eff;
                    sd.AlphaMode = DXGI_ALPHA_MODE_UNSPECIFIED;
                    sd.Flags = 0;

                    const HRESULT hw_hr = dxgi_factory->CreateSwapChainForHwnd(
                        device, io_hwnd, &sd, nullptr, nullptr, &swap_chain);
                    if (SUCCEEDED(hw_hr) && swap_chain) {
                        (void)dxgi_factory->MakeWindowAssociation(io_hwnd, DXGI_MWA_NO_ALT_ENTER);
                        mode = RenderMode::HwndFallback;
                        break;
                    }
                    if (swap_chain) {
                        swap_chain->Release();
                        swap_chain = nullptr;
                    }
                }
            }
        }

        if (!swap_chain || !io_hwnd) {
            release();
            return false;
        }

        width = init_w;
        height = init_h;
        if (!create_rtv()) {
            release();
            return false;
        }
        return true;
    }

    HRESULT create_composition(HWND hwnd, UINT w, UINT h) {
        // Resolve the owning device through a DXGI resource. The device returned
        // by D3D11CreateDevice itself can also be a graphics middleware proxy.
        ComPtr<ID3D11Texture2D> probe;
        HRESULT hr = create_render_texture(device, 1u, 1u, probe.GetAddressOf());
        if (FAILED(hr))
            return hr;
        ComPtr<IDXGISurface> dxgi_surface;
        hr = probe.As(&dxgi_surface);
        if (FAILED(hr))
            return hr;
        hr = dxgi_surface->GetDevice(IID_PPV_ARGS(composition_d3d_device.GetAddressOf()));
        if (FAILED(hr))
            return hr;
        composition_d3d_device->GetImmediateContext(composition_context.GetAddressOf());
        ComPtr<IDXGIDevice> dxgi_device;
        hr = composition_d3d_device.As(&dxgi_device);
        if (FAILED(hr))
            return hr;

        dcomp_mod = LoadLibraryExW(L"dcomp.dll", nullptr, LOAD_LIBRARY_SEARCH_SYSTEM32);
        if (!dcomp_mod)
            return HRESULT_FROM_WIN32(GetLastError());
        const auto create_device = reinterpret_cast<DCompositionCreateDeviceFn>(
            GetProcAddress(dcomp_mod, "DCompositionCreateDevice"));
        if (!create_device)
            return HRESULT_FROM_WIN32(GetLastError());

        hr = create_device(dxgi_device.Get(), IID_PPV_ARGS(&dcomp_device));
        if (SUCCEEDED(hr))
            hr = dcomp_device->CreateTargetForHwnd(hwnd, TRUE, &dcomp_target);
        if (SUCCEEDED(hr))
            hr = dcomp_device->CreateVisual(&dcomp_visual);
        if (SUCCEEDED(hr))
            hr = dcomp_target->SetRoot(dcomp_visual);
        if (SUCCEEDED(hr))
            hr = create_composition_surface(w, h);
        if (FAILED(hr))
            return hr;

        const float transparent[4]{};
        composition_context->ClearRenderTargetView(rtv, transparent);
        return present_composition();
    }

    static HRESULT create_render_texture(ID3D11Device* owner, UINT w, UINT h, ID3D11Texture2D** texture) {
        D3D11_TEXTURE2D_DESC desc{};
        desc.Width = w;
        desc.Height = h;
        desc.MipLevels = 1u;
        desc.ArraySize = 1u;
        desc.Format = kOverlayFormat;
        desc.SampleDesc.Count = 1u;
        desc.BindFlags = D3D11_BIND_RENDER_TARGET;
        return owner->CreateTexture2D(&desc, nullptr, texture);
    }

    HRESULT create_composition_surface(UINT w, UINT h) {
        ComPtr<IDCompositionSurface> surface;
        HRESULT hr = dcomp_device->CreateSurface(
            w, h, kOverlayFormat, DXGI_ALPHA_MODE_PREMULTIPLIED, surface.GetAddressOf());
        if (FAILED(hr))
            return hr;

        ComPtr<ID3D11Texture2D> texture;
        hr = create_render_texture(composition_d3d_device.Get(), w, h, texture.GetAddressOf());
        if (FAILED(hr))
            return hr;
        ComPtr<ID3D11RenderTargetView> view;
        hr = composition_d3d_device->CreateRenderTargetView(texture.Get(), nullptr, view.GetAddressOf());
        if (FAILED(hr))
            return hr;
        hr = dcomp_visual->SetContent(surface.Get());
        if (FAILED(hr))
            return hr;

        composition_context->OMSetRenderTargets(0, nullptr, nullptr);
        release_rtv();
        rtv = view.Detach();
        render_texture = std::move(texture);
        dcomp_surface = std::move(surface);
        width = w;
        height = h;
        return S_OK;
    }

    HRESULT present_composition() {
        ComPtr<IDXGISurface2> surface;
        POINT offset{};
        HRESULT hr = dcomp_surface->BeginDraw(nullptr, IID_PPV_ARGS(surface.GetAddressOf()), &offset);
        if (FAILED(hr))
            return hr;

        // The target may be a tile within a larger texture. Copy just this
        // frame at the compositor's offset and leave neighboring pixels alone.
        ComPtr<ID3D11Texture2D> destination;
        UINT subresource = 0u;
        hr = surface->GetResource(IID_PPV_ARGS(destination.GetAddressOf()), &subresource);
        if (SUCCEEDED(hr)) {
            const D3D11_BOX frame{0u, 0u, 0u, width, height, 1u};
            composition_context->OMSetRenderTargets(0, nullptr, nullptr);
            composition_context->CopySubresourceRegion(
                destination.Get(), subresource, static_cast<UINT>(offset.x),
                static_cast<UINT>(offset.y), 0u, render_texture.Get(), 0u, &frame);
        }
        const HRESULT end_hr = dcomp_surface->EndDraw();
        if (FAILED(hr))
            return hr;
        return FAILED(end_hr) ? end_hr : dcomp_device->Commit();
    }

    HRESULT present() {
        return mode == RenderMode::DirectComposition ? present_composition() : swap_chain->Present(1, 0);
    }

    ID3D11Device* render_device() const noexcept {
        return composition_d3d_device ? composition_d3d_device.Get() : device;
    }

    ID3D11DeviceContext* render_context() const noexcept {
        return composition_context ? composition_context.Get() : context;
    }

    bool create_rtv() {
        release_rtv();
        if (!swap_chain || !device) {
            return false;
        }
        ID3D11Texture2D* back_buffer = nullptr;
        const HRESULT hr = swap_chain->GetBuffer(0, IID_PPV_ARGS(&back_buffer));
        if (FAILED(hr) || !back_buffer) {
            return false;
        }
        const HRESULT rtv_hr = device->CreateRenderTargetView(back_buffer, nullptr, &rtv);
        back_buffer->Release();
        return SUCCEEDED(rtv_hr) && rtv != nullptr;
    }

    void release_rtv() noexcept {
        if (rtv) {
            rtv->Release();
            rtv = nullptr;
        }
    }

    HRESULT resize(UINT new_w, UINT new_h) {
        if (!context || !device || new_w == 0 || new_h == 0 ||
            new_w > D3D11_REQ_TEXTURE2D_U_OR_V_DIMENSION ||
            new_h > D3D11_REQ_TEXTURE2D_U_OR_V_DIMENSION) {
            return E_INVALIDARG;
        }
        if (new_w == width && new_h == height && rtv != nullptr) {
            return S_OK;
        }
        if (mode == RenderMode::DirectComposition)
            return create_composition_surface(new_w, new_h);

        context->OMSetRenderTargets(0, nullptr, nullptr);
        release_rtv();
        const HRESULT hr = swap_chain->ResizeBuffers(0, new_w, new_h, kOverlayFormat, 0);
        if (FAILED(hr))
            return hr;
        width = new_w;
        height = new_h;
        return create_rtv() ? S_OK : E_FAIL;
    }

    void release_composition() noexcept {
        dcomp_surface.Reset();
        render_texture.Reset();
        if (dcomp_visual) {
            dcomp_visual->Release();
            dcomp_visual = nullptr;
        }
        if (dcomp_target) {
            dcomp_target->Release();
            dcomp_target = nullptr;
        }
        if (dcomp_device) {
            dcomp_device->Release();
            dcomp_device = nullptr;
        }
        if (dcomp_mod) {
            FreeLibrary(dcomp_mod);
            dcomp_mod = nullptr;
        }
        composition_context.Reset();
        composition_d3d_device.Reset();
    }

    void release() noexcept {
        if (auto* active_context = render_context())
            active_context->OMSetRenderTargets(0, nullptr, nullptr);
        release_rtv();
        release_composition();
        if (swap_chain) {
            swap_chain->Release();
            swap_chain = nullptr;
        }
        if (context) {
            context->Release();
            context = nullptr;
        }
        if (device) {
            device->Release();
            device = nullptr;
        }
        if (d3d11_sys_mod) {
            FreeLibrary(d3d11_sys_mod);
            d3d11_sys_mod = nullptr;
        }
        mode = RenderMode::None;
        width = 0;
        height = 0;
    }
};

} // namespace

OverlayD3D11::OverlayD3D11() = default;

OverlayD3D11::~OverlayD3D11() {
    stop();
}

bool OverlayD3D11::start(MenuUi* ui,
                         std::function<HudState()> hud_provider,
                         std::function<void()> on_quick_waypoint,
                         std::function<void()> on_worker_exit,
                         const vise_host_api_v1* host) {
    if (!ui) {
        return false;
    }

    std::lock_guard<std::mutex> lk(g_overlay_lifecycle_mutex);
    if (running_.load(std::memory_order_acquire)) {
        return false;
    }

    // Reap any previously finished worker thread before spawning a new one.
    if (worker_.joinable()) {
        worker_.join();
    }

    ui_ = ui;
    hud_provider_ = std::move(hud_provider);
    on_quick_waypoint_ = std::move(on_quick_waypoint);
    on_worker_exit_ = std::move(on_worker_exit);
    host_ = host;
    stop_requested_.store(false, std::memory_order_release);
    overlay_hwnd_.store(0, std::memory_order_release);
    running_.store(true, std::memory_order_release);

    try {
        worker_ = std::thread([this]() {
            thread_main();
            // Every way out of thread_main() ends here, including the overlay
            // window being closed from outside stop(). start() and stop() join
            // this thread before touching on_worker_exit_ again.
            if (on_worker_exit_) {
                try {
                    on_worker_exit_();
                } catch (...) {
                }
            }
        });
    } catch (...) {
        running_.store(false, std::memory_order_release);
        return false;
    }
    return true;
}

void OverlayD3D11::stop() {
    std::lock_guard<std::mutex> lk(g_overlay_lifecycle_mutex);
    stop_requested_.store(true, std::memory_order_release);

    const HWND hwnd = reinterpret_cast<HWND>(overlay_hwnd_.load(std::memory_order_acquire));
    if (hwnd && IsWindow(hwnd)) {
        // Non-blocking async hide ensures a topmost overlay HWND never lingers on screen
        // even if shutdown races with a busy frame.
        ShowWindowAsync(hwnd, SW_HIDE);
        PostMessageW(hwnd, WM_CLOSE, 0, 0);
    }

    if (worker_.joinable()) {
        if (worker_.get_id() == std::this_thread::get_id()) {
            worker_.detach();
        } else {
            worker_.join();
        }
    }

    overlay_hwnd_.store(0, std::memory_order_release);
    running_.store(false, std::memory_order_release);
}

void OverlayD3D11::thread_main() {
    if (stop_requested_.load(std::memory_order_acquire)) {
        running_.store(false, std::memory_order_release);
        return;
    }

    enable_thread_per_monitor_dpi_awareness();
    HINSTANCE hinst = GetModuleHandleW(nullptr);

    WNDCLASSEXW wc{};
    wc.cbSize = sizeof(wc);
    wc.style = CS_HREDRAW | CS_VREDRAW;
    wc.lpfnWndProc = overlay_wnd_proc;
    wc.hInstance = hinst;
    wc.lpszClassName = kOverlayClassName;

    const bool registered_class = (RegisterClassExW(&wc) != 0);
    if (!registered_class && GetLastError() != ERROR_CLASS_ALREADY_EXISTS) {
        running_.store(false, std::memory_order_release);
        return;
    }

    HWND hwnd = nullptr;
    D3D11State d3d{};
    art::PreviewD3D11 pictures;
    ImGuiContext* ctx = nullptr;
    ImFont* body_font = nullptr;
    ImFont* bold_font = nullptr;
    ImFont* title_font = nullptr;
    ImVector<ImWchar> cjk_ranges;
    std::uint64_t loaded_i18n_rev = 0u;
    bool loaded_full_cjk = false;
    float loaded_font_density = 1.0f;
    bool imgui_win32_inited = false;
    bool imgui_dx11_inited = false;

    auto ensure_imgui_context = [&]() -> bool {
        if (ctx) {
            return true;
        }
        IMGUI_CHECKVERSION();
        ctx = ImGui::CreateContext();
        if (!ctx) {
            return false;
        }
        ImGui::SetCurrentContext(ctx);
        ImGuiIO& io = ImGui::GetIO();
        io.IniFilename = nullptr;
        io.LogFilename = nullptr;
        io.ConfigFlags |= ImGuiConfigFlags_NoMouseCursorChange;

        loaded_full_cjk = global_menu_i18n().active_language_needs_cjk();
        loaded_i18n_rev = global_menu_i18n().revision();
        build_d3d11_overlay_fonts(
            io, loaded_font_density, loaded_full_cjk, cjk_ranges, body_font, bold_font, title_font);
        return true;
    };

    auto shutdown_d3d_backends = [&]() {
        if (imgui_dx11_inited) {
            ImGui_ImplDX11_Shutdown();
            imgui_dx11_inited = false;
        }
        if (imgui_win32_inited) {
            ImGui_ImplWin32_Shutdown();
            imgui_win32_inited = false;
        }
        pictures.reset();
        d3d.release();
    };

    const bool wine_runtime = is_running_under_wine();
    MenuWindowIni menu_window_ini{};
    {
        wchar_t exe_buf[MAX_PATH]{};
        const DWORD exe_len = GetModuleFileNameW(nullptr, exe_buf, MAX_PATH);
        if (exe_len > 0u && exe_len < MAX_PATH) {
            std::wstring ini_path(exe_buf, exe_len);
            const std::size_t slash = ini_path.find_last_of(L"\\/");
            if (slash != std::wstring::npos) {
                ini_path.resize(slash + 1u);
                ini_path.append(L"vise.ini");
                HANDLE hfile = CreateFileW(ini_path.c_str(), GENERIC_READ,
                                           FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                                           nullptr, OPEN_EXISTING, FILE_ATTRIBUTE_NORMAL, nullptr);
                if (hfile != INVALID_HANDLE_VALUE) {
                    char buf[8192]{};
                    DWORD read_bytes = 0u;
                    if (ReadFile(hfile, buf, static_cast<DWORD>(sizeof(buf)), &read_bytes, nullptr) &&
                        read_bytes > 0u) {
                        menu_window_ini = parse_menu_window_ini(std::string_view(buf, read_bytes));
                    }
                    CloseHandle(hfile);
                }
            }
        }
    }
    const bool popup_suppressed = overlay_popup_suppressed(wine_runtime, menu_window_ini);
    bool allow_composition = !wine_runtime;
    HRESULT composition_hr = S_OK;
    RenderMode logged_mode = RenderMode::None;
    auto init_graphics = [&](int init_x, int init_y, UINT init_w, UINT init_h, HWND owner) -> bool {
        shutdown_d3d_backends();
        if (!ensure_imgui_context()) {
            return false;
        }
        if (!d3d.create(hinst, hwnd, overlay_hwnd_, init_x, init_y, init_w, init_h,
                        owner, allow_composition, composition_hr) || !hwnd) {
            return false;
        }
        imgui_win32_inited = ImGui_ImplWin32_Init(hwnd);
        if (!imgui_win32_inited) {
            shutdown_d3d_backends();
            return false;
        }
        imgui_dx11_inited = ImGui_ImplDX11_Init(d3d.render_device(), d3d.render_context());
        if (!imgui_dx11_inited) {
            shutdown_d3d_backends();
            return false;
        }
        if (d3d.mode != logged_mode) {
            const vise::Host host(host_);
            if (d3d.mode == RenderMode::DirectComposition) {
                host.log(VISE_LOG_INFO, "vise-menu: using a native DirectComposition surface for the D3D11 overlay");
            } else if (wine_runtime) {
                host.log(VISE_LOG_INFO, "vise-menu: using the D3D11 HWND swapchain under Wine");
            } else {
                char message[160]{};
                std::snprintf(message, sizeof(message),
                              "vise-menu: using the D3D11 HWND swapchain after DirectComposition failed (0x%08lX)",
                              static_cast<unsigned long>(composition_hr));
                host.log(VISE_LOG_WARN, message);
            }
            logged_mode = d3d.mode;
        }
        return true;
    };

    InputPoller input{};
    XInputDynamic xinput{};
    MenuSoundPlayer sound{};
    std::int64_t current_now_ms = 0;

    ui_->set_feedback_callback([&](MenuSoundEvent ev) {
        sound.play(ev);
        if (!input.last_input_was_gamepad) {
            return;
        }
        switch (ev) {
            case MenuSoundEvent::Navigate:
            case MenuSoundEvent::SliderStep:
                xinput.trigger_pulse(0u, 5200u, current_now_ms, 22);
                break;
            case MenuSoundEvent::Select:
            case MenuSoundEvent::ToggleOn:
            case MenuSoundEvent::Favorite:
                xinput.trigger_pulse(4200u, 11800u, current_now_ms, 36);
                break;
            case MenuSoundEvent::ToggleOff:
            case MenuSoundEvent::Back:
                xinput.trigger_pulse(0u, 7600u, current_now_ms, 26);
                break;
            case MenuSoundEvent::Open:
            case MenuSoundEvent::Close:
                xinput.trigger_pulse(5000u, 9000u, current_now_ms, 32);
                break;
            default:
                break;
        }
    });

    HWND target_hwnd = nullptr;
    HostKeyIatGuard host_key_guard{};
    RECT last_overlay_rect{0, 0, 0, 0};
    bool overlay_visible = false;
    bool graphics_ready = false;
    bool seen_target_ready = false;
    int consecutive_render_faults = 0;
    const auto start_time = Clock::now();
    auto first_target_ready_time = start_time;
    auto last_frame_time = start_time;
    auto last_window_scan = Clock::time_point{};
    auto next_device_retry = Clock::time_point{};
    auto last_z_raise = Clock::time_point{};
    bool last_game_foreground = false;
    bool logged_exclusive_hint = false;

    // Unconditional RAII teardown guard: guarantees that on ANY exit path (normal stop,
    // C++ exception, or early return) the overlay HWND is hidden and destroyed, input
    // suppression is cleared, and D3D11/ImGui resources are released cleanly.
    struct ThreadCleanupGuard {
        OverlayD3D11* self;
        MenuUi* ui;
        HostKeyIatGuard* key_guard;
        XInputDynamic* xinput;
        HWND* hwnd_ptr;
        ImGuiContext** ctx_ptr;
        HINSTANCE hinst;
        bool registered_class;
        std::function<void()> shutdown_d3d;

        ~ThreadCleanupGuard() {
            if (ui) {
                try { ui->set_feedback_callback({}); } catch (...) {}
            }
            if (key_guard) {
                key_guard->uninstall();
            }
            if (xinput) {
                xinput->set_suppress_mask(0u);
                xinput->stop_vibration();
            }
            if (hwnd_ptr && *hwnd_ptr && IsWindow(*hwnd_ptr)) {
                ShowWindow(*hwnd_ptr, SW_HIDE);
            }
            if (shutdown_d3d) {
                run_guarded_phase("cleanup.d3d", [&]() { shutdown_d3d(); });
            }
            if (ctx_ptr && *ctx_ptr) {
                run_guarded_phase("cleanup.imgui_ctx", [&]() {
                    ImGui::DestroyContext(*ctx_ptr);
                });
                *ctx_ptr = nullptr;
            }
            if (self) {
                self->overlay_hwnd_.store(0, std::memory_order_release);
            }
            if (hwnd_ptr && *hwnd_ptr) {
                if (IsWindow(*hwnd_ptr)) {
                    ShowWindow(*hwnd_ptr, SW_HIDE);
                    DestroyWindow(*hwnd_ptr);
                }
                *hwnd_ptr = nullptr;
            }
            if (registered_class) {
                UnregisterClassW(kOverlayClassName, hinst);
            }
            if (self) {
                self->running_.store(false, std::memory_order_release);
            }
            global_overlay_input_state().clear_publisher();
        }
    } cleanup_guard{
        this,
        ui_,
        &host_key_guard,
        &xinput,
        &hwnd,
        &ctx,
        hinst,
        registered_class,
        shutdown_d3d_backends,
    };

    // Captured once. Without vise_core.dll (unit tests) settled() is immediate.
    OverlayBootWait boot_wait = OverlayBootWait::capture();
    ExternalHudClient external_hud{};
    HudState cached_hud{};
    Clock::time_point last_hud_poll{};
    bool prev_menu_open = false;
    bool last_any_content = false;

    try {
    bool quit = false;
    while (!quit && !stop_requested_.load(std::memory_order_acquire)) {
        MSG msg{};
        while (PeekMessageW(&msg, nullptr, 0, 0, PM_REMOVE)) {
            if (msg.message == WM_QUIT) {
                quit = true;
                break;
            }
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        if (quit || stop_requested_.load(std::memory_order_acquire)) {
            break;
        }

        const auto now = Clock::now();
        current_now_ms = std::chrono::duration_cast<std::chrono::milliseconds>(now - start_time).count();
        const float dt_sec = std::chrono::duration<float>(now - last_frame_time).count();
        last_frame_time = now;

        if (hwnd && (!IsWindow(hwnd) || GetWindowLongPtrW(hwnd, GWLP_USERDATA) != 0)) {
            vise::Host(host_).log(VISE_LOG_WARN, "vise-menu: overlay window lost; recreating on demand");
            run_guarded_phase("frame.window_reset", [&]() { shutdown_d3d_backends(); });
            overlay_hwnd_.store(0, std::memory_order_release);
            if (IsWindow(hwnd)) {
                DestroyWindow(hwnd);
            }
            hwnd = nullptr;
            graphics_ready = false;
            overlay_visible = false;
            next_device_retry = now;
        }

        // Track the game process's primary visible non-overlay window.
        // Cache target_hwnd until !IsWindow(target_hwnd) instead of calling
        // EnumWindows() every 500 ms while the game window is valid and visible.
        if (!target_hwnd || !IsWindow(target_hwnd)) {
            target_hwnd = nullptr;
            if (last_window_scan == Clock::time_point{} ||
                (now - last_window_scan) >= std::chrono::milliseconds(500)) {
                target_hwnd = find_game_window(hwnd);
                last_window_scan = now;
            }
        } else if (!IsWindowVisible(target_hwnd) &&
                   (now - last_window_scan) >= std::chrono::milliseconds(500)) {
            if (HWND replacement = find_game_window(hwnd)) {
                target_hwnd = replacement;
            }
            last_window_scan = now;
        }

        RECT target_rect{};
        // Stay visible while the game window is on screen, including when the
        // player focuses another monitor. Navigation input is still gated on
        // is_process_foreground() inside InputPoller::tick.
        const bool target_ready = target_hwnd && IsWindow(target_hwnd) &&
                                  IsWindowVisible(target_hwnd) && !IsIconic(target_hwnd) &&
                                  get_client_screen_rect(target_hwnd, target_rect);
        const bool game_foreground = target_ready && is_process_foreground();
        global_overlay_input_state().publish_from_overlay(game_foreground, &InputPoller::vk_down);

        if (!target_ready) {
            ui_->apply_open_request(false);
            (void)ui_->apply_dev_actions(false);
            if (ui_->is_open()) {
                ui_->set_open(false);
                if (hud_provider_) {
                    (void)run_guarded_phase("frame.target_lost", [&]() { (void)hud_provider_(); });
                }
            }
            if (overlay_visible && hwnd) {
                ShowWindow(hwnd, SW_HIDE);
                overlay_visible = false;
            }
            external_hud.clear();
            input.reset_all();
            host_key_guard.update(false, false);
            xinput.set_suppress_mask(0u);
            xinput.stop_vibration();
            Sleep(16);
            continue;
        }

        if (!seen_target_ready) {
            seen_target_ready = true;
            first_target_ready_time = now;
        }

        const int target_x = target_rect.left;
        const int target_y = target_rect.top;
        const std::int64_t raw_w = static_cast<std::int64_t>(target_rect.right) - target_rect.left;
        const std::int64_t raw_h = static_cast<std::int64_t>(target_rect.bottom) - target_rect.top;
        if (raw_w <= 0 || raw_h <= 0 ||
            raw_w > D3D11_REQ_TEXTURE2D_U_OR_V_DIMENSION ||
            raw_h > D3D11_REQ_TEXTURE2D_U_OR_V_DIMENSION) {
            if (ui_->is_open()) {
                ui_->set_open(false);
                if (hud_provider_) {
                    (void)run_guarded_phase("frame.target_lost", [&]() { (void)hud_provider_(); });
                }
            }
            if (overlay_visible && hwnd) {
                ShowWindow(hwnd, SW_HIDE);
                overlay_visible = false;
            }
            external_hud.clear();
            input.reset_all();
            host_key_guard.update(false, false);
            xinput.set_suppress_mask(0u);
            xinput.stop_vibration();
            Sleep(16);
            continue;
        }

        const UINT target_w = static_cast<UINT>(raw_w);
        const UINT target_h = static_cast<UINT>(raw_h);

        // Poll keyboard/gamepad input and drain queued toasts/settings BEFORE touching
        // any overlay HWND or D3D11 device so idle gameplay stays completely untouched.
        // Guarded against C++ and SEH faults so F4 / Backspace / gamepad toggle stay alive.
        (void)run_guarded_phase("frame.input", [&]() {
            input.tick(ui_, xinput, current_now_ms);
            ui_->apply_open_request(target_ready);
            (void)ui_->apply_dev_actions(game_foreground);
        });
        const bool menu_open_now = ui_->is_open();
        host_key_guard.update(menu_open_now, menu_open_now && ui_->is_filter_active());
        xinput.set_suppress_mask(gamepad_suppress_mask(menu_open_now, ui_->settings().lock_game_input));
        const bool hud_poll_due =
            (last_hud_poll == Clock::time_point{}) ||
            menu_open_now || prev_menu_open || last_any_content ||
            global_overlay_input_state().fast_hud_poll() ||
            (now - last_hud_poll) >= std::chrono::milliseconds(250);
        if (hud_provider_ && hud_poll_due) {
            (void)run_guarded_phase("frame.hud_provider", [&]() {
                cached_hud = hud_provider_();
            });
            last_hud_poll = now;
        }
        prev_menu_open = menu_open_now;
        const HudState& hud = cached_hud;

        const bool menu_any_content = ui_->has_visible_content(hud);
        last_any_content = menu_any_content;
        const bool hwnd_fallback = wine_runtime || d3d.mode == RenderMode::HwndFallback;
        if (!hwnd_fallback && !popup_suppressed) {
            (void)run_guarded_phase("frame.external_hud_poll", [&]() {
                external_hud.poll(static_cast<float>(target_w),
                                  static_cast<float>(target_h),
                                  ctx ? body_font : nullptr,
                                  ctx ? bold_font : nullptr);
            });
        } else {
            external_hud.clear();
        }
        const bool any_content = menu_any_content || external_hud.has_commands();
        const bool ready_for_passive =
            graphics_ready || (now - first_target_ready_time) >= std::chrono::milliseconds(1500);
        const bool should_show = overlay_hwnd_should_show(
            ui_->is_open(), any_content, ready_for_passive, hwnd_fallback, popup_suppressed);

        if (!graphics_ready) {
            (void)boot_wait.settled();
        }

        if (!should_show) {
            if (overlay_visible && hwnd) {
                ShowWindow(hwnd, SW_HIDE);
                overlay_visible = false;
            }
            Sleep(16);
            continue;
        }

        // Lazy-initialize D3D11 + ImGui only after the game window is live and the user
        // actually opens the menu or enables visible HUD content (avoids early-boot DXGI
        // deadlocks under Wine/DXVK and keeps zero overlay HWND during idle gameplay).
        // Also wait out VODKA's boot shader compile: D3D11CreateDevice takes the same
        // NVIDIA driver lock as the DX12 dummy device.
        if (!graphics_ready) {
            if (!boot_wait.settled()) {
                Sleep(16);
                continue;
            }
            if (now < next_device_retry) {
                Sleep(16);
                continue;
            }
            bool init_ok = false;
            (void)run_guarded_phase("frame.init_graphics", [&]() {
                init_ok = init_graphics(target_x, target_y, target_w, target_h, target_hwnd);
            });
            if (init_ok) {
                graphics_ready = true;
                last_overlay_rect = RECT{0, 0, 0, 0};
                if (d3d.mode == RenderMode::HwndFallback && !ui_->is_open()) {
                    // In HWND-fallback mode (Wine/DXVK), only render while the menu is open.
                    Sleep(16);
                    continue;
                }
            } else {
                if (hwnd && IsWindow(hwnd)) {
                    ShowWindow(hwnd, SW_HIDE);
                    overlay_visible = false;
                }
                next_device_retry = now + std::chrono::milliseconds(500);
                Sleep(16);
                continue;
            }
        }

        // Compute desired overlay HWND rectangle:
        // - DirectComposition (Windows): full game client area with per-pixel alpha.
        // - HwndFallback (Wine / DXVK): compact popup tightly framing the menu panel so
        //   the rest of the game viewport remains completely unobstructed.
        RECT desired_rect = target_rect;
        MenuPanelBounds panel_bounds{};
        if (d3d.mode == RenderMode::HwndFallback) {
            panel_bounds = ui_->menu_panel_bounds(static_cast<float>(target_w), static_cast<float>(target_h));
            const int px = static_cast<int>(std::floor(panel_bounds.x));
            const int py = static_cast<int>(std::floor(panel_bounds.y));
            const int pw = std::clamp(
                static_cast<int>(std::ceil(panel_bounds.width)),
                16, static_cast<int>(target_w));
            const int ph = std::clamp(
                static_cast<int>(std::ceil(panel_bounds.height)),
                16, static_cast<int>(target_h));
            desired_rect.left = target_x + px;
            desired_rect.top = target_y + py;
            desired_rect.right = desired_rect.left + pw;
            desired_rect.bottom = desired_rect.top + ph;
            clamp_rect_to_target_monitor(target_hwnd, target_rect, desired_rect);
        }

        const UINT desired_w = static_cast<UINT>(std::max<LONG>(16, desired_rect.right - desired_rect.left));
        const UINT desired_h = static_cast<UINT>(std::max<LONG>(16, desired_rect.bottom - desired_rect.top));

        const bool rect_changed = (desired_rect.left != last_overlay_rect.left) ||
                                  (desired_rect.top != last_overlay_rect.top) ||
                                  (desired_rect.right != last_overlay_rect.right) ||
                                  (desired_rect.bottom != last_overlay_rect.bottom);

        const bool became_visible = !overlay_visible;
        const bool foreground_changed = game_foreground != last_game_foreground;
        const bool owner_mismatch =
            overlay_owner_hwnd(hwnd) != desired_overlay_owner(hwnd, target_hwnd);
        const bool z_stale = overlay_z_order_stale(hwnd, target_hwnd);
        const bool z_due = z_stale &&
            (last_z_raise == Clock::time_point{} ||
             (now - last_z_raise) >= std::chrono::milliseconds(200));
        if (owner_mismatch) {
            bind_overlay_owner(hwnd, target_hwnd);
        }

        if (rect_changed || became_visible) {
            ensure_click_through_styles(hwnd, d3d.mode == RenderMode::DirectComposition);
            const bool want_topmost = wine_runtime || game_foreground;
            sync_overlay_topmost_style(hwnd, want_topmost);
            SetWindowPos(
                hwnd,
                overlay_insert_after(wine_runtime, game_foreground, target_hwnd),
                desired_rect.left,
                desired_rect.top,
                static_cast<int>(desired_w),
                static_cast<int>(desired_h),
                overlay_pos_flags(hwnd, SWP_SHOWWINDOW));
            if (!overlay_visible) {
                ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                overlay_visible = true;
            }
            last_overlay_rect = desired_rect;
            last_z_raise = now;
        } else if (foreground_changed || owner_mismatch || z_due) {
            raise_overlay_above_game(hwnd, target_hwnd, wine_runtime, game_foreground, false);
            last_z_raise = now;
        }
        last_game_foreground = game_foreground;

        if (!logged_exclusive_hint && wine_runtime && d3d.mode == RenderMode::HwndFallback &&
            overlay_visible && game_window_looks_exclusive_fullscreen(target_hwnd)) {
            logged_exclusive_hint = true;
            vise::Host(host_).log(
                VISE_LOG_INFO,
                "vise-menu: D3D11 overlay is a separate window and the game looks exclusive-fullscreen, "
                "so it can stay behind the game on Wine/Wayland. Press Alt+Enter for borderless, or set "
                "frame_gen_compat = off in vise.ini.");
        }

        if (desired_w != d3d.width || desired_h != d3d.height || d3d.rtv == nullptr) {
            HRESULT resize_hr = E_FAIL;
            const bool resize_no_fault = run_guarded_phase("frame.resize", [&]() {
                resize_hr = d3d.resize(desired_w, desired_h);
            });
            if (!resize_no_fault || FAILED(resize_hr)) {
                const bool device_lost = resize_no_fault &&
                    (is_device_lost_hr(resize_hr) ||
                     is_device_lost_hr(d3d.render_device()->GetDeviceRemovedReason()));
                const bool composition_failed = d3d.mode == RenderMode::DirectComposition && !device_lost;
                if (composition_failed) {
                    composition_hr = resize_hr;
                    allow_composition = false;
                }
                // ResizeBuffers can fail without a device removal. Recreating
                // the backends also recovers from an invalid swapchain/RTV.
                run_guarded_phase("frame.resize_reset", [&]() { shutdown_d3d_backends(); });
                graphics_ready = false;
                if (overlay_visible && hwnd) {
                    ShowWindow(hwnd, SW_HIDE);
                    overlay_visible = false;
                }
                next_device_retry = now + std::chrono::milliseconds(150);
                Sleep(16);
                continue;
            }
        }

        RECT ov_client{};
        if (!hwnd || !GetClientRect(hwnd, &ov_client) ||
            ov_client.right <= ov_client.left || ov_client.bottom <= ov_client.top ||
            d3d.rtv == nullptr || d3d.context == nullptr) {
            Sleep(16);
            continue;
        }

        bool in_imgui_frame = false;
        ImDrawData* draw_data = nullptr;
        const bool ui_render_ok = run_guarded_phase("frame.ui_render", [&]() {
            const std::uint64_t cur_i18n_rev = global_menu_i18n().revision();
            const bool need_full_cjk = global_menu_i18n().active_language_needs_cjk();
            const float want_density = menu_font_density(
                ui_->settings(), static_cast<float>(target_w), static_cast<float>(target_h), need_full_cjk);
            if ((cur_i18n_rev != loaded_i18n_rev && (need_full_cjk || loaded_full_cjk)) ||
                std::fabs(want_density - loaded_font_density) > 0.01f) {
                ImGui_ImplDX11_InvalidateDeviceObjects();
                build_d3d11_overlay_fonts(
                    ImGui::GetIO(), want_density, need_full_cjk, cjk_ranges, body_font, bold_font, title_font);
                ImGui_ImplDX11_CreateDeviceObjects();
                loaded_full_cjk = need_full_cjk;
                loaded_font_density = want_density;
                loaded_i18n_rev = cur_i18n_rev;
            } else {
                loaded_i18n_rev = cur_i18n_rev;
            }

            ImGui_ImplDX11_NewFrame();
            ImGui_ImplWin32_NewFrame();
            if (d3d.mode == RenderMode::HwndFallback) {
                // Render menu using full game dimensions so MenuUi layout math is identical,
                // then crop/project onto the compact HWND swapchain via DisplayPos/DisplaySize.
                ImGui::GetIO().DisplaySize = ImVec2(static_cast<float>(target_w), static_cast<float>(target_h));
            }
            ImGui::NewFrame();
            in_imgui_frame = true;

            ImDrawList* dl = ImGui::GetBackgroundDrawList();
            if (d3d.mode != RenderMode::HwndFallback && external_hud.has_commands()) {
                (void)external_hud.render(dl,
                                          static_cast<float>(target_w),
                                          static_cast<float>(target_h),
                                          body_font,
                                          bold_font);
            }
            ui_->render(
                dl,
                static_cast<float>(target_w),
                static_cast<float>(target_h),
                title_font,
                body_font,
                bold_font,
                hud,
                dt_sec,
                [&](art::Picture pic, float x, float y, float w, float h) {
                    return pictures.draw(d3d.render_device(), dl, pic, x, y, w, h);
                });

            ImGui::Render();
            in_imgui_frame = false;
            draw_data = ImGui::GetDrawData();
            if (d3d.mode == RenderMode::HwndFallback && draw_data) {
                draw_data->DisplayPos = ImVec2(panel_bounds.x, panel_bounds.y);
                draw_data->DisplaySize = ImVec2(static_cast<float>(d3d.width), static_cast<float>(d3d.height));
            }
        });

        if (!ui_render_ok) {
            if (in_imgui_frame) {
                (void)run_guarded_phase("frame.imgui_endframe_recover", [&]() {
                    ImGui::EndFrame();
                });
            }
            ++consecutive_render_faults;
            if (consecutive_render_faults >= 3) {
                // Repeated faults on the active page: reset back to root and close so
                // a broken page can never trap the overlay on screen.
                run_noexcept_action("frame.recover_reset_root", [&]() {
                    ui_->reset_to_root();
                    ui_->set_open(false);
                    ui_->push_toast("Overlay recovered from render error (press F4 to reopen)");
                });
                if (overlay_visible && hwnd) {
                    ShowWindow(hwnd, SW_HIDE);
                    overlay_visible = false;
                }
                consecutive_render_faults = 0;
            }
            Sleep(16);
            continue;
        }
        consecutive_render_faults = 0;

        HRESULT present_hr = S_OK;
        const bool present_ok = run_guarded_phase("frame.d3d_present", [&]() {
            const float bg_rgba[4] = {
                d3d.mode == RenderMode::HwndFallback ? 0.045f : 0.0f,
                d3d.mode == RenderMode::HwndFallback ? 0.065f : 0.0f,
                d3d.mode == RenderMode::HwndFallback ? 0.105f : 0.0f,
                d3d.mode == RenderMode::HwndFallback ? 1.0f : 0.0f,
            };
            auto* const context = d3d.render_context();
            context->OMSetRenderTargets(1, &d3d.rtv, nullptr);
            D3D11_VIEWPORT vp{};
            vp.TopLeftX = 0.0f;
            vp.TopLeftY = 0.0f;
            vp.Width = static_cast<float>(d3d.width);
            vp.Height = static_cast<float>(d3d.height);
            vp.MinDepth = 0.0f;
            vp.MaxDepth = 1.0f;
            context->RSSetViewports(1, &vp);
            context->ClearRenderTargetView(d3d.rtv, bg_rgba);
            if (draw_data) {
                ImGui_ImplDX11_RenderDrawData(draw_data);
            }
            present_hr = d3d.present();
        });

        if (!present_ok || FAILED(present_hr)) {
            const bool device_lost = present_ok &&
                (is_device_lost_hr(present_hr) ||
                 is_device_lost_hr(d3d.render_device()->GetDeviceRemovedReason()));
            if (d3d.mode == RenderMode::DirectComposition && !device_lost) {
                composition_hr = present_ok ? present_hr : E_FAIL;
                allow_composition = false;
            }
            run_guarded_phase("frame.present_reset", [&]() { shutdown_d3d_backends(); });
            graphics_ready = false;
            if (overlay_visible && hwnd) {
                ShowWindow(hwnd, SW_HIDE);
                overlay_visible = false;
            }
            next_device_retry = Clock::now() + std::chrono::milliseconds(present_ok ? 150 : 250);
        } else if (present_hr == DXGI_STATUS_OCCLUDED) {
            Sleep(16);
        } else if (d3d.mode == RenderMode::DirectComposition) {
            // Commit queues the update without the pacing of Present(1, 0).
            std::this_thread::sleep_until(now + std::chrono::milliseconds(16));
        }
    }
    } catch (const std::exception& e) {
        log_overlay_fault("thread_main", e.what(), 0u);
    } catch (...) {
        log_overlay_fault("thread_main", "unhandled C++ exception", 0u);
    }
}

} // namespace vise_menu
