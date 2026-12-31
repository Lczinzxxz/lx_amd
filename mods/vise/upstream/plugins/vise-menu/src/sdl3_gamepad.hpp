#pragma once

#include "freecam_photo.hpp"

#if defined(_WIN32) && !defined(PENGVIN_NATIVE)
#  ifndef WIN32_LEAN_AND_MEAN
#    define WIN32_LEAN_AND_MEAN
#  endif
#  ifndef NOMINMAX
#    define NOMINMAX
#  endif
#  include <Windows.h>
#endif

#include <algorithm>
#include <cmath>
#include <cstddef>
#include <cstdint>
#include <mutex>
#include <string>
#include <string_view>

namespace vise_menu {

enum class GamepadKind : std::uint8_t {
    None      = 0,
    Xbox      = 1,
    DualSense = 2,
    DualShock = 3,
    Nintendo  = 4,
    Generic   = 5,
};

enum class GamepadBackend : std::uint8_t {
    None   = 0,
    XInput = 1,
    Sdl3   = 2,
    Hid    = 3,
};

[[nodiscard]] inline constexpr bool is_playstation_gamepad(GamepadKind kind) noexcept {
    return kind == GamepadKind::DualSense || kind == GamepadKind::DualShock;
}

[[nodiscard]] inline constexpr const char* gamepad_kind_label(GamepadKind kind) noexcept {
    switch (kind) {
        case GamepadKind::Xbox:      return "Xbox";
        case GamepadKind::DualSense: return "DualSense";
        case GamepadKind::DualShock: return "DualShock";
        case GamepadKind::Nintendo:  return "Nintendo";
        case GamepadKind::Generic:   return "Generic";
        case GamepadKind::None:
        default:                     return "None";
    }
}

[[nodiscard]] inline constexpr const char* gamepad_backend_label(GamepadBackend backend) noexcept {
    switch (backend) {
        case GamepadBackend::XInput: return "XInput";
        case GamepadBackend::Sdl3:   return "SDL3";
        case GamepadBackend::Hid:    return "HID";
        case GamepadBackend::None:
        default:                     return "None";
    }
}

[[nodiscard]] inline std::string format_active_controller_diag(GamepadKind kind,
                                                               GamepadBackend backend) {
    if (kind == GamepadKind::None || backend == GamepadBackend::None) {
        return "None";
    }
    std::string out = gamepad_kind_label(kind);
    out += " (";
    out += gamepad_backend_label(backend);
    out += ')';
    return out;
}

// Normalized portable gamepad button bitmasks (with PlayStation & Xbox aliases).
inline constexpr std::uint32_t kPadBtnSouth         = 1u << 0;
inline constexpr std::uint32_t kPadBtnCross         = kPadBtnSouth;
inline constexpr std::uint32_t kPadBtnEast          = 1u << 1;
inline constexpr std::uint32_t kPadBtnCircle        = kPadBtnEast;
inline constexpr std::uint32_t kPadBtnWest          = 1u << 2;
inline constexpr std::uint32_t kPadBtnSquare        = kPadBtnWest;
inline constexpr std::uint32_t kPadBtnNorth         = 1u << 3;
inline constexpr std::uint32_t kPadBtnTriangle      = kPadBtnNorth;
inline constexpr std::uint32_t kPadBtnLeftShoulder  = 1u << 4;
inline constexpr std::uint32_t kPadBtnLB            = kPadBtnLeftShoulder;
inline constexpr std::uint32_t kPadBtnL1            = kPadBtnLeftShoulder;
inline constexpr std::uint32_t kPadBtnRightShoulder = 1u << 5;
inline constexpr std::uint32_t kPadBtnRB            = kPadBtnRightShoulder;
inline constexpr std::uint32_t kPadBtnR1            = kPadBtnRightShoulder;
inline constexpr std::uint32_t kPadBtnBack          = 1u << 6;
inline constexpr std::uint32_t kPadBtnCreate        = kPadBtnBack;
inline constexpr std::uint32_t kPadBtnStart         = 1u << 7;
inline constexpr std::uint32_t kPadBtnOptions       = kPadBtnStart;
inline constexpr std::uint32_t kPadBtnLeftStick     = 1u << 8;
inline constexpr std::uint32_t kPadBtnLS            = kPadBtnLeftStick;
inline constexpr std::uint32_t kPadBtnL3            = kPadBtnLeftStick;
inline constexpr std::uint32_t kPadBtnRightStick    = 1u << 9;
inline constexpr std::uint32_t kPadBtnRS            = kPadBtnRightStick;
inline constexpr std::uint32_t kPadBtnR3            = kPadBtnRightStick;
inline constexpr std::uint32_t kPadBtnTouchpad      = 1u << 10;
inline constexpr std::uint32_t kPadBtnDpadUp        = 1u << 11;
inline constexpr std::uint32_t kPadBtnDpadDown      = 1u << 12;
inline constexpr std::uint32_t kPadBtnDpadLeft      = 1u << 13;
inline constexpr std::uint32_t kPadBtnDpadRight     = 1u << 14;

// Clean-room documented SDL3 ABI constants (matches SDL3/SDL_init.h and SDL3/SDL_gamepad.h).
inline constexpr std::uint32_t kSdlInitGamepad = 0x00002000u;

inline constexpr int kSdlGamepadTypeUnknown                 = 0;
inline constexpr int kSdlGamepadTypeStandard                = 1;
inline constexpr int kSdlGamepadTypeXbox360                 = 2;
inline constexpr int kSdlGamepadTypeXboxOne                 = 3;
inline constexpr int kSdlGamepadTypePs3                     = 4;
inline constexpr int kSdlGamepadTypePs4                     = 5;
inline constexpr int kSdlGamepadTypePs5                     = 6;
inline constexpr int kSdlGamepadTypeNintendoSwitchPro       = 7;
inline constexpr int kSdlGamepadTypeNintendoSwitchJoyconL   = 8;
inline constexpr int kSdlGamepadTypeNintendoSwitchJoyconR   = 9;
inline constexpr int kSdlGamepadTypeNintendoSwitchJoyconPr  = 10;
inline constexpr int kSdlGamepadTypeGameCube                = 11;

inline constexpr int kSdlGamepadButtonSouth         = 0;
inline constexpr int kSdlGamepadButtonEast          = 1;
inline constexpr int kSdlGamepadButtonWest          = 2;
inline constexpr int kSdlGamepadButtonNorth         = 3;
inline constexpr int kSdlGamepadButtonBack          = 4;
inline constexpr int kSdlGamepadButtonGuide         = 5;
inline constexpr int kSdlGamepadButtonStart         = 6;
inline constexpr int kSdlGamepadButtonLeftStick     = 7;
inline constexpr int kSdlGamepadButtonRightStick    = 8;
inline constexpr int kSdlGamepadButtonLeftShoulder  = 9;
inline constexpr int kSdlGamepadButtonRightShoulder = 10;
inline constexpr int kSdlGamepadButtonDpadUp        = 11;
inline constexpr int kSdlGamepadButtonDpadDown      = 12;
inline constexpr int kSdlGamepadButtonDpadLeft      = 13;
inline constexpr int kSdlGamepadButtonDpadRight     = 14;
inline constexpr int kSdlGamepadButtonTouchpad      = 20;

inline constexpr int kSdlGamepadAxisLeftX        = 0;
inline constexpr int kSdlGamepadAxisLeftY        = 1;
inline constexpr int kSdlGamepadAxisRightX       = 2;
inline constexpr int kSdlGamepadAxisRightY       = 3;
inline constexpr int kSdlGamepadAxisLeftTrigger  = 4;
inline constexpr int kSdlGamepadAxisRightTrigger = 5;

// USB Vendor / Product IDs for PlayStation, Xbox, and Nintendo controllers.
inline constexpr std::uint16_t kUsbVidSony            = 0x054Cu;
inline constexpr std::uint16_t kUsbPidDualSense       = 0x0CE6u;
inline constexpr std::uint16_t kUsbPidDualSenseEdge   = 0x0DF2u;
inline constexpr std::uint16_t kUsbPidDualShock4V1    = 0x05C4u;
inline constexpr std::uint16_t kUsbPidDualShock4V2    = 0x09CCu;
inline constexpr std::uint16_t kUsbPidDualShock4Dongle = 0x0BA0u;
inline constexpr std::uint16_t kUsbPidDualShock3      = 0x0268u;
inline constexpr std::uint16_t kUsbVidMicrosoft       = 0x045Eu;
inline constexpr std::uint16_t kUsbVidNintendo        = 0x057Eu;

// Classifies an SDL3 gamepad using SDL_GamepadType plus USB VID/PID fallback.
[[nodiscard]] inline constexpr GamepadKind classify_sdl3_gamepad_type(
    int sdl_type, std::uint16_t vid, std::uint16_t pid) noexcept {
    switch (sdl_type) {
        case kSdlGamepadTypePs5:
            return GamepadKind::DualSense;
        case kSdlGamepadTypePs4:
        case kSdlGamepadTypePs3:
            return GamepadKind::DualShock;
        case kSdlGamepadTypeXbox360:
        case kSdlGamepadTypeXboxOne:
            return GamepadKind::Xbox;
        case kSdlGamepadTypeNintendoSwitchPro:
        case kSdlGamepadTypeNintendoSwitchJoyconL:
        case kSdlGamepadTypeNintendoSwitchJoyconR:
        case kSdlGamepadTypeNintendoSwitchJoyconPr:
        case kSdlGamepadTypeGameCube:
            return GamepadKind::Nintendo;
        default:
            break;
    }

    if (vid == kUsbVidSony) {
        if (pid == kUsbPidDualSense || pid == kUsbPidDualSenseEdge) {
            return GamepadKind::DualSense;
        }
        if (pid == kUsbPidDualShock4V1 || pid == kUsbPidDualShock4V2 ||
            pid == kUsbPidDualShock4Dongle || pid == kUsbPidDualShock3) {
            return GamepadKind::DualShock;
        }
        return GamepadKind::Generic;
    }
    if (vid == kUsbVidMicrosoft) {
        return GamepadKind::Xbox;
    }
    if (vid == kUsbVidNintendo) {
        return GamepadKind::Nintendo;
    }
    return GamepadKind::Generic;
}

// Normalizes a signed 16-bit stick axis into [-1.0, +1.0].
// SDL3 Y axes are +down, so pass invert=true to normalize to +up.
[[nodiscard]] inline float normalize_sdl3_stick_axis(std::int16_t raw, bool invert = false) noexcept {
    const float norm = std::clamp(static_cast<float>(raw) / 32767.0f, -1.0f, 1.0f);
    return invert ? -norm : norm;
}

// Normalizes an SDL3 trigger axis [0..32767] into [0.0, 1.0].
[[nodiscard]] inline float normalize_sdl3_trigger_axis(std::int16_t raw) noexcept {
    if (raw <= 0) {
        return 0.0f;
    }
    return std::clamp(static_cast<float>(raw) / 32767.0f, 0.0f, 1.0f);
}

// Applies a clean linear deadzone to a normalized [0.0, 1.0] trigger axis.
[[nodiscard]] inline float apply_trigger_deadzone(float raw, float deadzone = 0.10f) noexcept {
    if (!std::isfinite(raw)) {
        return 0.0f;
    }
    const float clamped = std::clamp(raw, 0.0f, 1.0f);
    const float dz = std::clamp(deadzone, 0.0f, 0.9f);
    if (clamped <= dz) {
        return 0.0f;
    }
    return (clamped - dz) / (1.0f - dz);
}

struct GamepadSnapshot {
    bool connected = false;
    GamepadKind kind = GamepadKind::None;
    GamepadBackend backend = GamepadBackend::None;
    std::uint32_t buttons = 0u;
    float left_x = 0.0f;         // [-1..+1], +right
    float left_y = 0.0f;         // [-1..+1], +up
    float right_x = 0.0f;        // [-1..+1], +right
    float right_y = 0.0f;        // [-1..+1], +up
    float left_trigger = 0.0f;   // [0..1]
    float right_trigger = 0.0f;  // [0..1]
    std::string device_name;

    [[nodiscard]] bool has_button(std::uint32_t mask) const noexcept {
        return (buttons & mask) != 0u;
    }

    [[nodiscard]] bool has_any_activity(float stick_threshold = 0.25f,
                                        float trigger_threshold = 0.12f) const noexcept {
        if (!connected) {
            return false;
        }
        if (buttons != 0u) {
            return true;
        }
        const float lx = std::isfinite(left_x) ? std::fabs(left_x) : 0.0f;
        const float ly = std::isfinite(left_y) ? std::fabs(left_y) : 0.0f;
        const float rx = std::isfinite(right_x) ? std::fabs(right_x) : 0.0f;
        const float ry = std::isfinite(right_y) ? std::fabs(right_y) : 0.0f;
        const float lt = std::isfinite(left_trigger) ? left_trigger : 0.0f;
        const float rt = std::isfinite(right_trigger) ? right_trigger : 0.0f;
        return lx >= stick_threshold || ly >= stick_threshold ||
               rx >= stick_threshold || ry >= stick_threshold ||
               lt >= trigger_threshold || rt >= trigger_threshold;
    }
};

// Converts raw XInput state fields into a normalized GamepadSnapshot.
[[nodiscard]] inline GamepadSnapshot make_xinput_gamepad_snapshot(
    std::uint16_t xi_buttons,
    std::uint8_t left_trigger,
    std::uint8_t right_trigger,
    std::int16_t thumb_lx,
    std::int16_t thumb_ly,
    std::int16_t thumb_rx,
    std::int16_t thumb_ry) {
    GamepadSnapshot out{};
    out.connected = true;
    out.kind = GamepadKind::Xbox;
    out.backend = GamepadBackend::XInput;
    out.device_name = "Xbox Controller";

    std::uint32_t bits = 0u;
    if ((xi_buttons & 0x0001u) != 0u) bits |= kPadBtnDpadUp;
    if ((xi_buttons & 0x0002u) != 0u) bits |= kPadBtnDpadDown;
    if ((xi_buttons & 0x0004u) != 0u) bits |= kPadBtnDpadLeft;
    if ((xi_buttons & 0x0008u) != 0u) bits |= kPadBtnDpadRight;
    if ((xi_buttons & 0x0010u) != 0u) bits |= kPadBtnStart;
    if ((xi_buttons & 0x0020u) != 0u) bits |= kPadBtnBack;
    if ((xi_buttons & 0x0040u) != 0u) bits |= kPadBtnLeftStick;
    if ((xi_buttons & 0x0080u) != 0u) bits |= kPadBtnRightStick;
    if ((xi_buttons & 0x0100u) != 0u) bits |= kPadBtnLeftShoulder;
    if ((xi_buttons & 0x0200u) != 0u) bits |= kPadBtnRightShoulder;
    if ((xi_buttons & 0x1000u) != 0u) bits |= kPadBtnSouth;
    if ((xi_buttons & 0x2000u) != 0u) bits |= kPadBtnEast;
    if ((xi_buttons & 0x4000u) != 0u) bits |= kPadBtnWest;
    if ((xi_buttons & 0x8000u) != 0u) bits |= kPadBtnNorth;
    out.buttons = bits;

    out.left_x = normalize_sdl3_stick_axis(thumb_lx, false);
    out.left_y = normalize_sdl3_stick_axis(thumb_ly, false);
    out.right_x = normalize_sdl3_stick_axis(thumb_rx, false);
    out.right_y = normalize_sdl3_stick_axis(thumb_ry, false);
    out.left_trigger = static_cast<float>(left_trigger) / 255.0f;
    out.right_trigger = static_cast<float>(right_trigger) / 255.0f;
    return out;
}

// Projects a normalized GamepadSnapshot into the 16-bit XInput button bitmask used
// by GamepadNavPoller. Analog axes remain available to freecam.
[[nodiscard]] inline std::uint16_t gamepad_snapshot_to_nav_buttons(
    const GamepadSnapshot& snap) noexcept {
    if (!snap.connected) {
        return 0u;
    }

    std::uint16_t bits = 0u;
    if (snap.has_button(kPadBtnDpadUp))        bits = static_cast<std::uint16_t>(bits | 0x0001u);
    if (snap.has_button(kPadBtnDpadDown))      bits = static_cast<std::uint16_t>(bits | 0x0002u);
    if (snap.has_button(kPadBtnDpadLeft))      bits = static_cast<std::uint16_t>(bits | 0x0004u);
    if (snap.has_button(kPadBtnDpadRight))     bits = static_cast<std::uint16_t>(bits | 0x0008u);
    if (snap.has_button(kPadBtnStart))         bits = static_cast<std::uint16_t>(bits | 0x0010u);
    if (snap.has_button(kPadBtnBack))          bits = static_cast<std::uint16_t>(bits | 0x0020u);
    if (snap.has_button(kPadBtnLeftStick))     bits = static_cast<std::uint16_t>(bits | 0x0040u);
    if (snap.has_button(kPadBtnRightStick))    bits = static_cast<std::uint16_t>(bits | 0x0080u);
    if (snap.has_button(kPadBtnLeftShoulder))  bits = static_cast<std::uint16_t>(bits | 0x0100u);
    if (snap.has_button(kPadBtnRightShoulder)) bits = static_cast<std::uint16_t>(bits | 0x0200u);
    if (snap.has_button(kPadBtnSouth))         bits = static_cast<std::uint16_t>(bits | 0x1000u);
    if (snap.has_button(kPadBtnEast))          bits = static_cast<std::uint16_t>(bits | 0x2000u);
    if (snap.has_button(kPadBtnWest))          bits = static_cast<std::uint16_t>(bits | 0x4000u);
    if (snap.has_button(kPadBtnNorth))         bits = static_cast<std::uint16_t>(bits | 0x8000u);

    return bits;
}

// Maps a normalized GamepadSnapshot (DualSense, DualShock, Xbox, etc.) into Free-Cam flight inputs.
inline void apply_gamepad_to_freecam_input(const GamepadSnapshot& snap,
                                           FreecamInputState& fin) noexcept {
    if (!snap.connected) {
        return;
    }
    fin.move_right   += apply_stick_deadzone(snap.left_x);
    fin.move_forward += apply_stick_deadzone(snap.left_y);
    fin.look_yaw     -= apply_stick_deadzone(snap.right_x);
    fin.look_pitch   += apply_stick_deadzone(snap.right_y);

    const float lt = apply_trigger_deadzone(snap.left_trigger);
    const float rt = apply_trigger_deadzone(snap.right_trigger);
    fin.move_up += (rt - lt);

    if (snap.has_button(kPadBtnR1)) fin.roll_input += 1.0f;
    if (snap.has_button(kPadBtnL1)) fin.roll_input -= 1.0f;
    if (snap.has_button(kPadBtnR3)) fin.reset_roll = true;
}

// Merges an SDL3 gamepad snapshot with an XInput gamepad snapshot.
// Prefers an active SDL3 PlayStation (DualSense / DualShock) pad when connected,
// while switching seamlessly back to Xbox (XInput) whenever Xbox inputs are used.
[[nodiscard]] inline GamepadSnapshot merge_gamepad_snapshots(
    const GamepadSnapshot& sdl_pad,
    const GamepadSnapshot& xinput_pad,
    GamepadBackend last_active_backend = GamepadBackend::None) {
    if (!sdl_pad.connected && !xinput_pad.connected) {
        return GamepadSnapshot{};
    }
    if (sdl_pad.connected && !xinput_pad.connected) {
        return sdl_pad;
    }
    if (!sdl_pad.connected && xinput_pad.connected) {
        return xinput_pad;
    }

    const bool sdl_ps = is_playstation_gamepad(sdl_pad.kind);
    const bool sdl_active = sdl_pad.has_any_activity();
    const bool xi_active = xinput_pad.has_any_activity();

    if (sdl_active && !xi_active) {
        return sdl_pad;
    }
    if (xi_active && !sdl_active) {
        return xinput_pad;
    }
    if (sdl_active && xi_active) {
        return sdl_ps ? sdl_pad : xinput_pad;
    }

    // Both connected and idle: honor most recently active backend if known;
    // otherwise prefer a connected PlayStation SDL3 controller over XInput,
    // and prefer XInput over duplicate non-PlayStation SDL3 Xbox controllers.
    if (last_active_backend == GamepadBackend::XInput) {
        return xinput_pad;
    }
    if (last_active_backend == sdl_pad.backend) {
        return sdl_pad;
    }
    return sdl_ps ? sdl_pad : xinput_pad;
}

#if defined(_WIN32) && !defined(PENGVIN_NATIVE)

// Read controller state from the runner's initialized SDL3 instance.
class Sdl3GamepadPoller {
public:
    using WasInitFn              = std::uint32_t(__cdecl*)(std::uint32_t flags);
    using GetGamepadsFn          = std::uint32_t*(__cdecl*)(int* count);
    using GetGamepadFromIdFn     = void*(__cdecl*)(std::uint32_t instance_id);
    using GamepadConnectedFn     = bool(__cdecl*)(void* gamepad);
    using GetGamepadButtonFn     = bool(__cdecl*)(void* gamepad, int button);
    using GetGamepadAxisFn       = std::int16_t(__cdecl*)(void* gamepad, int axis);
    using GetGamepadTypeFn       = int(__cdecl*)(void* gamepad);
    using GetGamepadTypeForIdFn  = int(__cdecl*)(std::uint32_t instance_id);
    using GetGamepadVendorFn     = std::uint16_t(__cdecl*)(void* gamepad);
    using GetGamepadVendorForIdFn = std::uint16_t(__cdecl*)(std::uint32_t instance_id);
    using GetGamepadProductFn    = std::uint16_t(__cdecl*)(void* gamepad);
    using GetGamepadProductForIdFn = std::uint16_t(__cdecl*)(std::uint32_t instance_id);
    using GetGamepadNameFn       = const char*(__cdecl*)(void* gamepad);
    using RumbleGamepadFn        = bool(__cdecl*)(void* gamepad, std::uint16_t low_freq,
                                                  std::uint16_t high_freq, std::uint32_t duration_ms);
    using LockJoysticksFn        = void(__cdecl*)(void);
    using UnlockJoysticksFn      = void(__cdecl*)(void);
    using IsJoystickVirtualFn    = bool(__cdecl*)(std::uint32_t instance_id);
    using FreeFn                 = void(__cdecl*)(void* mem);

    Sdl3GamepadPoller() noexcept = default;

    ~Sdl3GamepadPoller() noexcept {
        shutdown();
    }

    Sdl3GamepadPoller(const Sdl3GamepadPoller&) = delete;
    Sdl3GamepadPoller& operator=(const Sdl3GamepadPoller&) = delete;

    [[nodiscard]] bool poll(std::int64_t /*now_ms*/, GamepadSnapshot& out) {
        out = GamepadSnapshot{};
        std::lock_guard<std::mutex> lk(mutex_);

        if (!ensure_sdl_ready_locked()) {
            return false;
        }

        JoyLockGuard joy_lock(lock_joysticks_, unlock_joysticks_);
        int count = 0;
        std::uint32_t* ids = get_gamepads_(&count);
        SdlFreeGuard ids_guard(sdl_free_, ids);

        void* pad = nullptr;
        std::uint32_t chosen_id = 0u;
        for (int i = 0; ids != nullptr && i < count; ++i) {
            const auto id = ids[i];
            if (id == 0u || (is_joystick_virtual_ && is_joystick_virtual_(id))) {
                continue;
            }
            void* candidate = get_gamepad_from_id_(id);
            if (!candidate || (gamepad_connected_ && !gamepad_connected_(candidate))) {
                continue;
            }
            const bool playstation = is_playstation_id_locked(id);
            if (playstation || !pad || id == last_active_id_) {
                pad = candidate;
                chosen_id = id;
            }
            if (playstation) {
                break;
            }
        }

        if (pad == nullptr) {
            return false;
        }
        last_active_id_ = chosen_id;
        read_pad_snapshot_locked(pad, out);
        return out.connected;
    }

    void rumble(std::uint16_t low_freq,
                std::uint16_t high_freq,
                std::uint32_t duration_ms) noexcept {
        std::lock_guard<std::mutex> lk(mutex_);
        if (!ensure_sdl_ready_locked() || rumble_gamepad_ == nullptr || last_active_id_ == 0u) {
            return;
        }
        JoyLockGuard joy_lock(lock_joysticks_, unlock_joysticks_);
        if (void* pad = get_gamepad_from_id_(last_active_id_)) {
            (void)rumble_gamepad_(pad, low_freq, high_freq, duration_ms);
        }
    }

    void shutdown() noexcept {
        std::lock_guard<std::mutex> lk(mutex_);
        clear_exports_locked();
        last_active_id_ = 0u;
    }

private:
    struct JoyLockGuard {
        UnlockJoysticksFn unlock = nullptr;
        bool held = false;
        JoyLockGuard(LockJoysticksFn lock_fn, UnlockJoysticksFn unlock_fn) noexcept {
            if (lock_fn != nullptr && unlock_fn != nullptr) {
                lock_fn();
                unlock = unlock_fn;
                held = true;
            }
        }
        JoyLockGuard(const JoyLockGuard&) = delete;
        JoyLockGuard& operator=(const JoyLockGuard&) = delete;
        ~JoyLockGuard() noexcept {
            if (held && unlock != nullptr) {
                unlock();
            }
        }
    };

    struct SdlFreeGuard {
        FreeFn free_fn = nullptr;
        void* ptr = nullptr;
        SdlFreeGuard(FreeFn fn, void* p) noexcept : free_fn(fn), ptr(p) {}
        SdlFreeGuard(const SdlFreeGuard&) = delete;
        SdlFreeGuard& operator=(const SdlFreeGuard&) = delete;
        ~SdlFreeGuard() noexcept {
            if (free_fn != nullptr && ptr != nullptr) {
                free_fn(ptr);
            }
        }
    };

    template <typename Fn>
    static Fn resolve_proc(HMODULE mod, const char* name) noexcept {
        return reinterpret_cast<Fn>(GetProcAddress(mod, name));
    }

    [[nodiscard]] bool is_module_live_locked() const noexcept {
        return sdl_module_ != nullptr && GetModuleHandleW(L"SDL3.dll") == sdl_module_;
    }

    void clear_exports_locked() noexcept {
        sdl_module_ = nullptr;
        was_init_ = nullptr;
        get_gamepads_ = nullptr;
        get_gamepad_from_id_ = nullptr;
        gamepad_connected_ = nullptr;
        get_gamepad_button_ = nullptr;
        get_gamepad_axis_ = nullptr;
        get_gamepad_type_ = nullptr;
        get_gamepad_type_for_id_ = nullptr;
        get_gamepad_vendor_ = nullptr;
        get_gamepad_vendor_for_id_ = nullptr;
        get_gamepad_product_ = nullptr;
        get_gamepad_product_for_id_ = nullptr;
        get_gamepad_name_ = nullptr;
        rumble_gamepad_ = nullptr;
        lock_joysticks_ = nullptr;
        unlock_joysticks_ = nullptr;
        is_joystick_virtual_ = nullptr;
        sdl_free_ = nullptr;
    }

    [[nodiscard]] bool resolve_exports_locked(HMODULE mod) noexcept {
        const auto was_init = resolve_proc<WasInitFn>(mod, "SDL_WasInit");
        const auto get_gamepads = resolve_proc<GetGamepadsFn>(mod, "SDL_GetGamepads");
        const auto get_button = resolve_proc<GetGamepadButtonFn>(mod, "SDL_GetGamepadButton");
        const auto get_axis = resolve_proc<GetGamepadAxisFn>(mod, "SDL_GetGamepadAxis");
        const auto sdl_free = resolve_proc<FreeFn>(mod, "SDL_free");
        const auto from_id = resolve_proc<GetGamepadFromIdFn>(mod, "SDL_GetGamepadFromID");

        const auto lock = resolve_proc<LockJoysticksFn>(mod, "SDL_LockJoysticks");
        const auto unlock = resolve_proc<UnlockJoysticksFn>(mod, "SDL_UnlockJoysticks");

        if (lock == nullptr || unlock == nullptr || was_init == nullptr || get_gamepads == nullptr || get_button == nullptr ||
            get_axis == nullptr || sdl_free == nullptr ||
            from_id == nullptr) {
            return false;
        }

        sdl_module_ = mod;
        was_init_ = was_init;
        get_gamepads_ = get_gamepads;
        get_gamepad_from_id_ = from_id;
        gamepad_connected_ = resolve_proc<GamepadConnectedFn>(mod, "SDL_GamepadConnected");
        get_gamepad_button_ = get_button;
        get_gamepad_axis_ = get_axis;
        get_gamepad_type_ = resolve_proc<GetGamepadTypeFn>(mod, "SDL_GetGamepadType");
        get_gamepad_type_for_id_ = resolve_proc<GetGamepadTypeForIdFn>(mod, "SDL_GetGamepadTypeForID");
        get_gamepad_vendor_ = resolve_proc<GetGamepadVendorFn>(mod, "SDL_GetGamepadVendor");
        get_gamepad_vendor_for_id_ = resolve_proc<GetGamepadVendorForIdFn>(mod, "SDL_GetGamepadVendorForID");
        get_gamepad_product_ = resolve_proc<GetGamepadProductFn>(mod, "SDL_GetGamepadProduct");
        get_gamepad_product_for_id_ = resolve_proc<GetGamepadProductForIdFn>(mod, "SDL_GetGamepadProductForID");
        get_gamepad_name_ = resolve_proc<GetGamepadNameFn>(mod, "SDL_GetGamepadName");
        rumble_gamepad_ = resolve_proc<RumbleGamepadFn>(mod, "SDL_RumbleGamepad");
        lock_joysticks_ = lock;
        unlock_joysticks_ = unlock;
        is_joystick_virtual_ = resolve_proc<IsJoystickVirtualFn>(mod, "SDL_IsJoystickVirtual");
        sdl_free_ = sdl_free;
        return true;
    }

    [[nodiscard]] bool ensure_sdl_ready_locked() noexcept {
        if (!is_module_live_locked()) {
            clear_exports_locked();
            last_active_id_ = 0u;
            const HMODULE mod = GetModuleHandleW(L"SDL3.dll");
            if (!mod || !resolve_exports_locked(mod)) {
                return false;
            }
        }
        return (was_init_(kSdlInitGamepad) & kSdlInitGamepad) != 0u;
    }

    [[nodiscard]] bool is_playstation_id_locked(std::uint32_t id) const noexcept {
        int sdl_type = kSdlGamepadTypeUnknown;
        std::uint16_t vid = 0u;
        std::uint16_t pid = 0u;
        if (get_gamepad_type_for_id_ != nullptr) {
            sdl_type = get_gamepad_type_for_id_(id);
        }
        if (get_gamepad_vendor_for_id_ != nullptr) {
            vid = get_gamepad_vendor_for_id_(id);
        }
        if (get_gamepad_product_for_id_ != nullptr) {
            pid = get_gamepad_product_for_id_(id);
        }
        if (sdl_type == kSdlGamepadTypeUnknown && vid == 0u && get_gamepad_from_id_ != nullptr) {
            if (void* pad = get_gamepad_from_id_(id)) {
                if (get_gamepad_type_ != nullptr) sdl_type = get_gamepad_type_(pad);
                if (get_gamepad_vendor_ != nullptr) vid = get_gamepad_vendor_(pad);
                if (get_gamepad_product_ != nullptr) pid = get_gamepad_product_(pad);
            }
        }
        return is_playstation_gamepad(classify_sdl3_gamepad_type(sdl_type, vid, pid));
    }

    void read_pad_snapshot_locked(void* pad, GamepadSnapshot& out) const {
        static constexpr struct { int sdl_btn; std::uint32_t bit; } kButtonMap[] = {
            {kSdlGamepadButtonSouth,         kPadBtnSouth},
            {kSdlGamepadButtonEast,          kPadBtnEast},
            {kSdlGamepadButtonWest,          kPadBtnWest},
            {kSdlGamepadButtonNorth,         kPadBtnNorth},
            {kSdlGamepadButtonBack,          kPadBtnBack},
            {kSdlGamepadButtonStart,         kPadBtnStart},
            {kSdlGamepadButtonLeftStick,     kPadBtnLeftStick},
            {kSdlGamepadButtonRightStick,    kPadBtnRightStick},
            {kSdlGamepadButtonLeftShoulder,  kPadBtnLeftShoulder},
            {kSdlGamepadButtonRightShoulder, kPadBtnRightShoulder},
            {kSdlGamepadButtonDpadUp,        kPadBtnDpadUp},
            {kSdlGamepadButtonDpadDown,      kPadBtnDpadDown},
            {kSdlGamepadButtonDpadLeft,      kPadBtnDpadLeft},
            {kSdlGamepadButtonDpadRight,     kPadBtnDpadRight},
            {kSdlGamepadButtonTouchpad,      kPadBtnTouchpad},
        };

        std::uint32_t bits = 0u;
        for (const auto& entry : kButtonMap) {
            if (get_gamepad_button_(pad, entry.sdl_btn)) {
                bits |= entry.bit;
            }
        }

        const int sdl_type = (get_gamepad_type_ != nullptr)
            ? get_gamepad_type_(pad)
            : kSdlGamepadTypeUnknown;
        const std::uint16_t vid = (get_gamepad_vendor_ != nullptr) ? get_gamepad_vendor_(pad) : 0u;
        const std::uint16_t pid = (get_gamepad_product_ != nullptr) ? get_gamepad_product_(pad) : 0u;

        out.connected = true;
        out.backend = GamepadBackend::Sdl3;
        out.kind = classify_sdl3_gamepad_type(sdl_type, vid, pid);
        out.buttons = bits;
        out.left_x = normalize_sdl3_stick_axis(get_gamepad_axis_(pad, kSdlGamepadAxisLeftX), false);
        out.left_y = normalize_sdl3_stick_axis(get_gamepad_axis_(pad, kSdlGamepadAxisLeftY), true);
        out.right_x = normalize_sdl3_stick_axis(get_gamepad_axis_(pad, kSdlGamepadAxisRightX), false);
        out.right_y = normalize_sdl3_stick_axis(get_gamepad_axis_(pad, kSdlGamepadAxisRightY), true);
        out.left_trigger = normalize_sdl3_trigger_axis(get_gamepad_axis_(pad, kSdlGamepadAxisLeftTrigger));
        out.right_trigger = normalize_sdl3_trigger_axis(get_gamepad_axis_(pad, kSdlGamepadAxisRightTrigger));

        if (get_gamepad_name_ != nullptr) {
            if (const char* name = get_gamepad_name_(pad)) {
                out.device_name = name;
            }
        }
        if (out.device_name.empty()) {
            out.device_name = gamepad_kind_label(out.kind);
        }
    }

    mutable std::mutex mutex_{};
    HMODULE sdl_module_ = nullptr;
    std::uint32_t last_active_id_ = 0u;

    WasInitFn was_init_ = nullptr;
    GetGamepadsFn get_gamepads_ = nullptr;
    GetGamepadFromIdFn get_gamepad_from_id_ = nullptr;
    GamepadConnectedFn gamepad_connected_ = nullptr;
    GetGamepadButtonFn get_gamepad_button_ = nullptr;
    GetGamepadAxisFn get_gamepad_axis_ = nullptr;
    GetGamepadTypeFn get_gamepad_type_ = nullptr;
    GetGamepadTypeForIdFn get_gamepad_type_for_id_ = nullptr;
    GetGamepadVendorFn get_gamepad_vendor_ = nullptr;
    GetGamepadVendorForIdFn get_gamepad_vendor_for_id_ = nullptr;
    GetGamepadProductFn get_gamepad_product_ = nullptr;
    GetGamepadProductForIdFn get_gamepad_product_for_id_ = nullptr;
    GetGamepadNameFn get_gamepad_name_ = nullptr;
    RumbleGamepadFn rumble_gamepad_ = nullptr;
    LockJoysticksFn lock_joysticks_ = nullptr;
    UnlockJoysticksFn unlock_joysticks_ = nullptr;
    IsJoystickVirtualFn is_joystick_virtual_ = nullptr;
    FreeFn sdl_free_ = nullptr;
};

#else

class Sdl3GamepadPoller {
public:
    Sdl3GamepadPoller() noexcept = default;
    ~Sdl3GamepadPoller() noexcept = default;
    Sdl3GamepadPoller(const Sdl3GamepadPoller&) = delete;
    Sdl3GamepadPoller& operator=(const Sdl3GamepadPoller&) = delete;

    [[nodiscard]] bool poll(std::int64_t /*now_ms*/, GamepadSnapshot& out) noexcept {
        out = GamepadSnapshot{};
        return false;
    }
    void rumble(std::uint16_t /*low_freq*/,
                std::uint16_t /*high_freq*/,
                std::uint32_t /*duration_ms*/) noexcept {}
    void shutdown() noexcept {}
};

#endif

} // namespace vise_menu
