#pragma once

#include "sdl3_gamepad.hpp"

#include <array>
#include <span>

#if defined(_WIN32) && !defined(PENGVIN_NATIVE)
#include <setupapi.h>
extern "C" {
#include <hidsdi.h>
}
#endif

namespace vise_menu {

[[nodiscard]] inline constexpr GamepadKind sony_hid_kind(std::uint16_t product) noexcept {
    switch (product) {
        case 0x05C4: case 0x09CC: case 0x0BA0: return GamepadKind::DualShock;
        case 0x0CE6: case 0x0DF2: return GamepadKind::DualSense;
        default: return GamepadKind::None;
    }
}

[[nodiscard]] inline bool decode_sony_hid_report(std::uint16_t product,
                                                std::span<const std::uint8_t> report,
                                                GamepadSnapshot& out) {
    const auto kind = sony_hid_kind(product);
    if (kind == GamepadKind::None || report.empty()) {
        return false;
    }

    // Sony USB reports start at byte 1. Enhanced Bluetooth reports add a
    // transport header. Basic Bluetooth reports use the DS4 button layout.
    std::size_t offset = 1u;
    bool sense_layout = kind == GamepadKind::DualSense;
    switch (report[0]) {
        case 0x01:
            sense_layout = sense_layout && report.size() > 10u;
            break;
        case 0x11:
            if (sense_layout || (report.size() > 1u && (report[1] & 0x80u) == 0u)) {
                return false;
            }
            offset = 3u;
            break;
        case 0x31:
            if (!sense_layout) {
                return false;
            }
            offset = 2u;
            break;
        default:
            return false;
    }

    const std::size_t buttons_at = sense_layout ? 7u : 4u;
    const std::size_t triggers_at = sense_layout ? 4u : 7u;
    if (report.size() < offset + buttons_at + 3u || report.size() < offset + triggers_at + 2u) {
        return false;
    }
    const auto data = report.subspan(offset);
    if (product == 0x0BA0 && data.size() > 31u && (data[31] & 0x04u)) {
        return false;
    }

    static constexpr std::array<std::uint32_t, 9> hats{
        kPadBtnDpadUp, kPadBtnDpadUp | kPadBtnDpadRight, kPadBtnDpadRight,
        kPadBtnDpadDown | kPadBtnDpadRight, kPadBtnDpadDown, kPadBtnDpadDown | kPadBtnDpadLeft,
        kPadBtnDpadLeft, kPadBtnDpadUp | kPadBtnDpadLeft, 0u
    };
    const auto hat = data[buttons_at] & 0x0Fu;
    std::uint32_t buttons = hat < hats.size() ? hats[hat] : 0u;
    const auto add = [&](std::size_t index, std::uint8_t mask, std::uint32_t button) {
        if (data[buttons_at + index] & mask) {
            buttons |= button;
        }
    };
    add(0, 0x10, kPadBtnSquare);
    add(0, 0x20, kPadBtnCross);
    add(0, 0x40, kPadBtnCircle);
    add(0, 0x80, kPadBtnTriangle);
    add(1, 0x01, kPadBtnL1);
    add(1, 0x02, kPadBtnR1);
    add(1, 0x10, kPadBtnCreate);
    add(1, 0x20, kPadBtnOptions);
    add(1, 0x40, kPadBtnL3);
    add(1, 0x80, kPadBtnR3);
    add(2, 0x02, kPadBtnTouchpad);

    const auto stick = [](std::uint8_t raw, bool invert) {
        const int centered = static_cast<int>(raw) - 128;
        const int scaled = centered < 0 ? centered * 256 : centered * 32767 / 127;
        return normalize_sdl3_stick_axis(static_cast<std::int16_t>(scaled), invert);
    };
    out.connected = true;
    out.kind = kind;
    out.backend = GamepadBackend::Hid;
    out.device_name = product == 0x0DF2 ? "DualSense Edge" :
        kind == GamepadKind::DualSense ? "DualSense" : "DualShock 4";
    out.buttons = buttons;
    out.left_x = stick(data[0], false);
    out.left_y = stick(data[1], true);
    out.right_x = stick(data[2], false);
    out.right_y = stick(data[3], true);
    out.left_trigger = data[triggers_at] / 255.0f;
    out.right_trigger = data[triggers_at + 1u] / 255.0f;
    return true;
}

#if defined(_WIN32) && !defined(PENGVIN_NATIVE)

class HidGamepadPoller {
public:
    HidGamepadPoller() = default;
    HidGamepadPoller(const HidGamepadPoller&) = delete;
    HidGamepadPoller& operator=(const HidGamepadPoller&) = delete;

    ~HidGamepadPoller() {
        shutdown();
        if (event_) CloseHandle(event_);
        if (setupapi_) FreeLibrary(setupapi_);
        if (hid_) FreeLibrary(hid_);
    }

    [[nodiscard]] bool poll(std::int64_t now_ms, GamepadSnapshot& out) {
        if (device_ == INVALID_HANDLE_VALUE && now_ms >= next_scan_ms_) {
            next_scan_ms_ = now_ms + 1000;
            if (resolve()) {
                scan();
                last_report_ms_ = now_ms;
            }
        }
        // Drain queued input while bounding the work done on the render thread.
        for (int i = 0; device_ != INVALID_HANDLE_VALUE && i < 16; ++i) {
            DWORD bytes = 0;
            if (pending_) {
                if (!GetOverlappedResult(device_, &read_, &bytes, FALSE)) {
                    if (GetLastError() != ERROR_IO_INCOMPLETE) {
                        pending_ = false;
                        shutdown();
                    }
                    break;
                }
                pending_ = false;
            } else {
                ResetEvent(event_);
                if (!ReadFile(device_, report_.data(), report_size_, &bytes, &read_)) {
                    pending_ = GetLastError() == ERROR_IO_PENDING;
                    if (!pending_) shutdown();
                    break;
                }
            }
            if (bytes == 0 || bytes > report_.size()) {
                shutdown();
                break;
            }
            if (decode_sony_hid_report(product_, {report_.data(), bytes}, latest_)) {
                last_report_ms_ = now_ms;
            } else {
                latest_ = {};
            }
        }
        if (device_ != INVALID_HANDLE_VALUE && now_ms - last_report_ms_ > 1000) {
            shutdown();
        }
        if (!latest_.connected) {
            return false;
        }
        out = latest_;
        return true;
    }

    void shutdown() noexcept {
        if (device_ != INVALID_HANDLE_VALUE) {
            if (pending_) {
                (void)CancelIoEx(device_, &read_);
                DWORD transferred = 0;
                (void)GetOverlappedResult(device_, &read_, &transferred, TRUE);
            }
            CloseHandle(device_);
        }
        device_ = INVALID_HANDLE_VALUE;
        pending_ = false;
        latest_ = {};
    }

private:
    template<class Fn>
    static bool load(HMODULE module, const char* name, Fn& out) noexcept {
        out = reinterpret_cast<Fn>(GetProcAddress(module, name));
        return out != nullptr;
    }

    [[nodiscard]] bool resolve() noexcept {
        if (hid_ || setupapi_) return resolved_;
        hid_ = LoadLibraryW(L"hid.dll");
        setupapi_ = LoadLibraryW(L"setupapi.dll");
        if (!hid_ || !setupapi_) return false;
        if (!event_) event_ = CreateEventW(nullptr, TRUE, FALSE, nullptr);
        read_.hEvent = event_;
        resolved_ = event_ &&
            load(hid_, "HidD_GetHidGuid", get_guid_) &&
            load(hid_, "HidD_GetAttributes", get_attributes_) &&
            load(hid_, "HidD_GetPreparsedData", get_preparsed_) &&
            load(hid_, "HidD_FreePreparsedData", free_preparsed_) &&
            load(hid_, "HidP_GetCaps", get_caps_) &&
            load(setupapi_, "SetupDiGetClassDevsW", get_devices_) &&
            load(setupapi_, "SetupDiEnumDeviceInterfaces", enum_interfaces_) &&
            load(setupapi_, "SetupDiGetDeviceInterfaceDetailW", get_detail_) &&
            load(setupapi_, "SetupDiDestroyDeviceInfoList", free_devices_);
        return resolved_;
    }

    void scan() noexcept {
        GUID guid{};
        get_guid_(&guid);
        const auto devices = get_devices_(&guid, nullptr, nullptr, DIGCF_PRESENT | DIGCF_DEVICEINTERFACE);
        if (devices == INVALID_HANDLE_VALUE) return;

        DWORD index = next_interface_;
        while (device_ == INVALID_HANDLE_VALUE) {
            SP_DEVICE_INTERFACE_DATA iface{};
            iface.cbSize = sizeof(iface);
            if (!enum_interfaces_(devices, nullptr, &guid, index, &iface)) {
                if (next_interface_ == 0) break;
                next_interface_ = 0;
                index = 0;
                continue;
            }
            ++index;

            // Device interface paths are variable length.
            alignas(SP_DEVICE_INTERFACE_DETAIL_DATA_W) std::array<std::byte, 4096> detail_buffer{};
            auto* detail = reinterpret_cast<SP_DEVICE_INTERFACE_DETAIL_DATA_W*>(detail_buffer.data());
            detail->cbSize = sizeof(*detail);
            if (!get_detail_(devices, &iface, detail, static_cast<DWORD>(detail_buffer.size()),
                             nullptr, nullptr)) continue;

            const auto handle = CreateFileW(detail->DevicePath, GENERIC_READ, FILE_SHARE_READ | FILE_SHARE_WRITE,
                                           nullptr, OPEN_EXISTING, FILE_FLAG_OVERLAPPED, nullptr);
            if (handle == INVALID_HANDLE_VALUE) continue;

            HIDD_ATTRIBUTES attr{};
            attr.Size = sizeof(attr);
            PHIDP_PREPARSED_DATA preparsed = nullptr;
            if (get_attributes_(handle, &attr) && attr.VendorID == 0x054Cu &&
                sony_hid_kind(attr.ProductID) != GamepadKind::None && get_preparsed_(handle, &preparsed)) {
                HIDP_CAPS caps{};
                const auto status = get_caps_(preparsed, &caps);
                (void)free_preparsed_(preparsed);
                if (status == HIDP_STATUS_SUCCESS && caps.UsagePage == 1u &&
                    (caps.Usage == 4u || caps.Usage == 5u) &&
                    caps.InputReportByteLength >= 10u && caps.InputReportByteLength <= report_.size()) {
                    device_ = handle;
                    product_ = attr.ProductID;
                    report_size_ = caps.InputReportByteLength;
                    next_interface_ = index;
                    continue;
                }
            }
            CloseHandle(handle);
        }
        (void)free_devices_(devices);
    }

    HMODULE hid_ = nullptr;
    HMODULE setupapi_ = nullptr;
    bool resolved_ = false;
    HANDLE event_ = nullptr;
    HANDLE device_ = INVALID_HANDLE_VALUE;
    OVERLAPPED read_{};
    bool pending_ = false;
    DWORD report_size_ = 0;
    DWORD next_interface_ = 0;
    std::uint16_t product_ = 0;
    std::array<std::uint8_t, 128> report_{};
    std::int64_t next_scan_ms_ = 0;
    std::int64_t last_report_ms_ = 0;
    GamepadSnapshot latest_{};

    decltype(&HidD_GetHidGuid) get_guid_ = nullptr;
    decltype(&HidD_GetAttributes) get_attributes_ = nullptr;
    decltype(&HidD_GetPreparsedData) get_preparsed_ = nullptr;
    decltype(&HidD_FreePreparsedData) free_preparsed_ = nullptr;
    decltype(&HidP_GetCaps) get_caps_ = nullptr;
    decltype(&SetupDiGetClassDevsW) get_devices_ = nullptr;
    decltype(&SetupDiEnumDeviceInterfaces) enum_interfaces_ = nullptr;
    decltype(&SetupDiGetDeviceInterfaceDetailW) get_detail_ = nullptr;
    decltype(&SetupDiDestroyDeviceInfoList) free_devices_ = nullptr;
};

#endif

class NativeGamepadPoller {
public:
    [[nodiscard]] bool poll(std::int64_t now_ms, GamepadSnapshot& out) {
        const bool sdl_connected = sdl_.poll(now_ms, out);
#if defined(_WIN32) && !defined(PENGVIN_NATIVE)
        if (sdl_connected && is_playstation_gamepad(out.kind)) {
            hid_.shutdown();
        } else if (hid_.poll(now_ms, out)) {
            return true;
        }
#endif
        return sdl_connected;
    }

    void rumble(std::uint16_t low, std::uint16_t high, std::uint32_t duration) noexcept {
        sdl_.rumble(low, high, duration);
    }

    void shutdown() noexcept {
        sdl_.shutdown();
#if defined(_WIN32) && !defined(PENGVIN_NATIVE)
        hid_.shutdown();
#endif
    }

private:
    Sdl3GamepadPoller sdl_{};
#if defined(_WIN32) && !defined(PENGVIN_NATIVE)
    HidGamepadPoller hid_{};
#endif
};

} // namespace vise_menu
