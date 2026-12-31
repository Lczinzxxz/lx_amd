#pragma once

#include <array>
#include <cstddef>
#include <cstdint>
#include <string_view>

namespace vise::core {
struct SonyPadState;
}

namespace vise::luau {

// Button bits. The low 16 are the documented XInput `wButtons` layout; the bits above them
// are ours, so analog triggers ("LT" / "RT") and PlayStation/SDL3 buttons ("GUIDE" / "TOUCHPAD")
// can be queried like any other button.
inline constexpr std::uint32_t pad_dpad_up = 0x0001u;
inline constexpr std::uint32_t pad_dpad_down = 0x0002u;
inline constexpr std::uint32_t pad_dpad_left = 0x0004u;
inline constexpr std::uint32_t pad_dpad_right = 0x0008u;
inline constexpr std::uint32_t pad_start = 0x0010u;
inline constexpr std::uint32_t pad_back = 0x0020u;
inline constexpr std::uint32_t pad_left_stick = 0x0040u;
inline constexpr std::uint32_t pad_right_stick = 0x0080u;
inline constexpr std::uint32_t pad_left_shoulder = 0x0100u;
inline constexpr std::uint32_t pad_right_shoulder = 0x0200u;
inline constexpr std::uint32_t pad_a = 0x1000u;
inline constexpr std::uint32_t pad_b = 0x2000u;
inline constexpr std::uint32_t pad_x = 0x4000u;
inline constexpr std::uint32_t pad_y = 0x8000u;
inline constexpr std::uint32_t pad_left_trigger = 0x10000u;
inline constexpr std::uint32_t pad_right_trigger = 0x20000u;
inline constexpr std::uint32_t pad_guide = 0x40000u;
inline constexpr std::uint32_t pad_touchpad = 0x80000u;

// Axis order in PadState::axes.
inline constexpr std::size_t pad_axis_lx = 0u;
inline constexpr std::size_t pad_axis_ly = 1u;
inline constexpr std::size_t pad_axis_rx = 2u;
inline constexpr std::size_t pad_axis_ry = 3u;
inline constexpr std::size_t pad_axis_lt = 4u;
inline constexpr std::size_t pad_axis_rt = 5u;
inline constexpr std::size_t pad_axis_count = 6u;

inline constexpr std::size_t pad_name_capacity = 128u;

enum class PadType : std::uint8_t {
    None = 0,
    DualSense,
    DualShock,
    Xbox,
    Nintendo,
    Generic,
};

enum class PadBackendKind : std::uint8_t {
    None = 0,
    Sdl3,
    XInput,
    Evdev,
    GameInput,
    Hid,
};

namespace sdl3 {

// Clean-room SDL3 C ABI enum values (no SDL3 header or static link dependency).
inline constexpr std::uint32_t kInitGamepad = 0x00002000u;

inline constexpr int kButtonSouth = 0;
inline constexpr int kButtonEast = 1;
inline constexpr int kButtonWest = 2;
inline constexpr int kButtonNorth = 3;
inline constexpr int kButtonBack = 4;
inline constexpr int kButtonGuide = 5;
inline constexpr int kButtonStart = 6;
inline constexpr int kButtonLeftStick = 7;
inline constexpr int kButtonRightStick = 8;
inline constexpr int kButtonLeftShoulder = 9;
inline constexpr int kButtonRightShoulder = 10;
inline constexpr int kButtonDpadUp = 11;
inline constexpr int kButtonDpadDown = 12;
inline constexpr int kButtonDpadLeft = 13;
inline constexpr int kButtonDpadRight = 14;
inline constexpr int kButtonTouchpad = 20;

inline constexpr int kAxisLeftX = 0;
inline constexpr int kAxisLeftY = 1;
inline constexpr int kAxisRightX = 2;
inline constexpr int kAxisRightY = 3;
inline constexpr int kAxisLeftTrigger = 4;
inline constexpr int kAxisRightTrigger = 5;

inline constexpr int kTypeUnknown = 0;
inline constexpr int kTypeStandard = 1;
inline constexpr int kTypeXbox360 = 2;
inline constexpr int kTypeXboxOne = 3;
inline constexpr int kTypePs3 = 4;
inline constexpr int kTypePs4 = 5;
inline constexpr int kTypePs5 = 6;
inline constexpr int kTypeNintendoSwitchPro = 7;
inline constexpr int kTypeNintendoSwitchJoyconLeft = 8;
inline constexpr int kTypeNintendoSwitchJoyconRight = 9;
inline constexpr int kTypeNintendoSwitchJoyconPair = 10;
inline constexpr int kTypeGameCube = 11;

inline constexpr std::uint16_t kVendorSony = 0x054Cu;
inline constexpr std::uint16_t kVendorMicrosoft = 0x045Eu;
inline constexpr std::uint16_t kVendorNintendo = 0x057Eu;

inline constexpr std::uint16_t kProductDualSense = 0x0CE6u;
inline constexpr std::uint16_t kProductDualSenseEdge = 0x0DF2u;
inline constexpr std::uint16_t kProductDualShock4V1 = 0x05C4u;
inline constexpr std::uint16_t kProductDualShock4V2 = 0x09CCu;
inline constexpr std::uint16_t kProductDualShock4Dongle = 0x0BA0u;
inline constexpr std::uint16_t kProductDualShock3 = 0x0268u;

} // namespace sdl3

// Dynamic SDL3 gamepad C API dispatch table. Resolved at runtime from an already-loaded
// SDL3 module on Windows (with a dlopen fallback on POSIX), or injected via
// set_sdl3_test_api().
struct Sdl3GamepadApi {
    std::uint32_t (*was_init)(std::uint32_t flags) = nullptr;
    bool (*init_subsystem)(std::uint32_t flags) = nullptr;
    void (*quit_subsystem)(std::uint32_t flags) = nullptr;
    void (*update_gamepads)(void) = nullptr;
    std::uint32_t* (*get_gamepads)(int* count) = nullptr;
    void* (*open_gamepad)(std::uint32_t instance_id) = nullptr;
    void (*close_gamepad)(void* gamepad) = nullptr;
    int (*get_gamepad_type)(void* gamepad) = nullptr;
    const char* (*get_gamepad_name)(void* gamepad) = nullptr;
    std::uint16_t (*get_gamepad_vendor)(void* gamepad) = nullptr;
    std::uint16_t (*get_gamepad_product)(void* gamepad) = nullptr;
    bool (*get_gamepad_button)(void* gamepad, int button) = nullptr;
    std::int16_t (*get_gamepad_axis)(void* gamepad, int axis) = nullptr;
    void (*sdl_free)(void* mem) = nullptr;
    bool (*gamepad_connected)(void* gamepad) = nullptr;
    void* (*get_gamepad_from_id)(std::uint32_t instance_id) = nullptr;
    void (*lock_joysticks)() = nullptr;
    void (*unlock_joysticks)() = nullptr;
};

struct PadState {
    bool connected = false;
    std::uint32_t buttons = 0u;
    // Sticks in [-1, 1] with the dead zone removed (up and right are positive);
    // triggers in [0, 1].
    std::array<float, pad_axis_count> axes{};
    PadType type = PadType::None;
    PadBackendKind backend = PadBackendKind::None;
    std::array<char, pad_name_capacity> name{};
    std::size_t name_len = 0u;

    std::string_view name_view() const noexcept
    {
        return std::string_view(name.data(), name_len);
    }

    bool operator==(const PadState&) const = default;
};

// Returns the lowercase Luau string for a controller family or backend.
std::string_view pad_type_name(PadType type) noexcept;
std::string_view pad_backend_name(PadBackendKind backend) noexcept;

// Resolves a case-insensitive button name ("A", "LB", "DPAD_UP", "LT", "START", ... and the
// PlayStation names "CROSS", "L1", "R2", "OPTIONS", "CREATE", "SHARE", "TOUCHPAD", "GUIDE", ...)
// to its button bit, or 0 if unknown.
std::uint32_t resolve_pad_button(std::string_view name) noexcept;

// Resolves a case-insensitive axis name ("LX", "LY", "RX", "RY", "LT", "RT") to its index in
// PadState::axes, or -1 if unknown.
int resolve_pad_axis(std::string_view name) noexcept;

// Classifies an SDL3 controller into a VISE PadType using SDL_GetGamepadType, USB vendor/product
// IDs (including Sony DualSense/DualShock VID/PID fallbacks), and optional display name.
PadType classify_sdl3_pad_type(int sdl_gamepad_type, std::uint16_t vendor_id,
                               std::uint16_t product_id, std::string_view name = {}) noexcept;

// Turns one raw XInput gamepad report into a PadState: removes the stick dead zones, scales
// to [-1, 1] / [0, 1], and sets the trigger button bits past the trigger threshold.
PadState make_pad_state(std::uint16_t buttons, std::uint8_t left_trigger,
                        std::uint8_t right_trigger, std::int16_t lx, std::int16_t ly,
                        std::int16_t rx, std::int16_t ry) noexcept;

// Turns one raw SDL3 gamepad snapshot into a PadState: negates SDL3's positive-down stick Y axes
// into VISE's positive-up convention, removes stick dead zones, scales [0, 32767] triggers to
// [0, 1], and sets trigger button bits past the trigger threshold.
PadState make_sdl3_pad_state(std::uint32_t buttons, std::int16_t left_trigger,
                             std::int16_t right_trigger, std::int16_t lx, std::int16_t ly,
                             std::int16_t rx, std::int16_t ry,
                             PadType type = PadType::Generic,
                             std::string_view name = {}) noexcept;

// Turns a PlayStation controller read from its HID reports into a PadState, by the same dead
// zones and trigger threshold as make_pad_state().
PadState make_sony_pad_state(const vise::core::SonyPadState& raw) noexcept;

// Injects a mock SDL3 API table for offline testing (pass nullptr to restore dynamic runtime
// probing). Resets cached backend state and closes any open handles cleanly.
void set_sdl3_test_api(const Sdl3GamepadApi* api) noexcept;

// Turns pad polling on (the first call also polls at once). Until a script asks about the
// pad, poll_pad_backend() does nothing. If no script asks while disconnected, polling
// disarms automatically after a brief grace window until requested again.
void request_pad_polling() noexcept;
[[nodiscard]] bool pad_polling_requested() noexcept;

// Reads the active gamepad once per tick from dynamically loaded SDL3 (preferring PlayStation /
// Nintendo controllers or whenever XInput slot 0 is empty), an already-loaded XInput module,
// or the title's GameInput device snapshot (which also covers controllers the runner owns
// outside XInput/SDL) on Windows. Never statically imports SDL3, XInput or GameInput.
void poll_pad_backend() noexcept;

// The matched title image base, so the GameInput fallback can find GameInputCreate in the
// title's bound import table. 0 disables the fallback (offline hosts and tests).
void set_pad_game_image_base(std::uint64_t image_base) noexcept;

// Converts one title GameInput gamepad reading (GameInputGamepadButtons bits, triggers 0..1,
// sticks -1..1 up/right positive) into a VISE PadState (backend "gameinput", generic type),
// removing the stick dead zones as the XInput and SDL3 readers do.
PadState make_game_input_pad_state(std::uint32_t buttons, float left_trigger, float right_trigger,
                                   float left_x, float left_y, float right_x,
                                   float right_y) noexcept;

// The state and metadata the last poll read.
const PadState& current_pad_state() noexcept;
std::string_view current_pad_type() noexcept;
std::string_view current_pad_name() noexcept;
std::string_view current_pad_backend() noexcept;

// Test pad (vise_luau_set_test_pad, for offline test hosts such as vise-mod-test): once on,
// the pad reads come from it instead of any real controller. reset_test_pad turns it on,
// unplugged with nothing pressed. set_test_pad holds a button (value != 0) or sets an axis
// (sticks -1..1, triggers 0..1) by the names vise.input takes, and plugs the pad in; false for
// an unknown name or a value out of range.
void reset_test_pad() noexcept;
bool set_test_pad(std::string_view name, float value) noexcept;

// Optional host gamepad provider (PengVIn HostApi.input.pad_state + pad_vendor).
// Returns true when the host provides gamepad state (connected or disconnected).
using HostPadFn = bool (*)(PadState& out) noexcept;
void set_host_pad_fn(HostPadFn fn) noexcept;

// Releases any gamepad handles and forgets polled state on plugin shutdown.
void shutdown_pad_backend() noexcept;

} // namespace vise::luau
