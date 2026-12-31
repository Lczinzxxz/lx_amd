#pragma once

// A PlayStation controller read from Windows' HID devices, for runners where
// nothing else shows one: no SDL3.dll in the process, no XInput device (a
// DualSense is none), and no pad in the title's GameInput snapshot.
//
// The device is opened for shared reading only. Nothing is ever sent to it, so
// the runner keeps the lights, triggers and rumble, and its own reading goes on.

#include <cstddef>
#include <cstdint>
#include <span>

namespace vise::core {

// Buttons are XInput's `wButtons` bits; these two are above them.
inline constexpr std::uint32_t sony_pad_guide = 0x10000u;
inline constexpr std::uint32_t sony_pad_touchpad = 0x20000u;

enum class SonyPadModel : std::uint8_t { dualshock4, dualsense };

struct SonyPadDevice {
    SonyPadModel model = SonyPadModel::dualsense;
    bool usb = true;     // false over Bluetooth, which lays the reports out differently
    bool dongle = false; // Sony's DualShock 4 USB adaptor: there also without a controller
};

// In XInput's units: sticks up and right are positive, triggers are 0 to 255.
struct SonyPadState {
    bool connected = false;
    SonyPadModel model = SonyPadModel::dualsense;
    std::uint32_t buttons = 0u;
    std::uint8_t left_trigger = 0u;
    std::uint8_t right_trigger = 0u;
    std::int16_t left_x = 0;
    std::int16_t left_y = 0;
    std::int16_t right_x = 0;
    std::int16_t right_y = 0;

    bool operator==(const SonyPadState&) const = default;
};

// Whether USB ids name a controller whose reports are known here. Sets the model
// and `dongle` of `out`.
[[nodiscard]] bool sony_pad_device(std::uint16_t vendor, std::uint16_t product,
                                   SonyPadDevice& out) noexcept;

// Whether a report of the adaptor, its id included, says that no controller is on it.
[[nodiscard]] bool sony_adaptor_is_empty(std::span<const std::uint8_t> report) noexcept;

// Reads one input report, its id included. False, with `out` unchanged, for a
// report that has no controls (another id, or too short). The adaptor's report
// without a controller gives a disconnected state.
[[nodiscard]] bool parse_sony_report(const SonyPadDevice& device,
                                     std::span<const std::uint8_t> report,
                                     SonyPadState& out) noexcept;

// The latest state of the first such controller; false when there is none, or when
// the environment has VISE_HID_PAD=0. An adaptor without a controller is passed over. Does
// not block: the first call starts a thread that finds and reads the device, and
// that ends by itself when nobody has asked for a few seconds. Always false
// outside Windows.
[[nodiscard]] bool read_sony_pad(SonyPadState& out) noexcept;

// Ends the thread and waits for it, for a module about to be unloaded.
void release_sony_pad() noexcept;

// Answers read_sony_pad() with `state` and starts no thread. nullptr ends that.
void set_sony_pad_for_tests(const SonyPadState* state) noexcept;

} // namespace vise::core
